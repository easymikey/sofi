//! One routing policy, connection pool and set of parsed packuments per command.

use std::{
    collections::BTreeSet,
    io::{self, Write as _},
    ops::ControlFlow,
    thread,
};

use sofi::{Cache, PackageDir};
use sofi_core::{
    config::ConfigEntries,
    fetch::{self, FetchStatus, Package, RegistryError},
    package_name::PackageName,
    pin::Pins,
    registries::{EnvCredentials, Registries},
    registry::{LegacyShasum, Packument},
    resolve::{self, Packuments},
};

use crate::{
    error::Error,
    shell::{
        archive, download_error,
        http::{HttpPool, download_tarball, fetch_packument},
    },
};

pub(crate) struct RegistryClient {
    http: HttpPool,
    routes: Registries,
    pub(crate) metadata: Packuments,
    pub(crate) cache: Option<Cache>,
    verbose: bool,
}

impl RegistryClient {
    pub(crate) fn new(settings: &ConfigEntries, verbose: bool) -> Self {
        let env = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)));
        Self {
            http: HttpPool::new(),
            routes: settings.registries(&EnvCredentials::from_vars(env)),
            metadata: Packuments::default(),
            cache: Cache::user(),
            verbose,
        }
    }
}

pub(crate) fn resolve<T>(
    client: &mut RegistryClient,
    wave: impl Fn(&Packuments) -> ControlFlow<Result<T, resolve::Error>, BTreeSet<PackageName>>,
) -> Result<T, Error> {
    loop {
        let missing = match wave(&client.metadata) {
            ControlFlow::Break(result) => return Ok(result?),
            ControlFlow::Continue(missing) => missing,
        };
        fetch_wave(client, missing)?;
    }
}

fn fetch_wave(client: &mut RegistryClient, missing: BTreeSet<PackageName>) -> Result<(), Error> {
    let names: Vec<_> =
        missing.into_iter().filter(|name| client.metadata.get(name).is_none()).collect();
    if names.is_empty() {
        return Err(resolve::Error::Unsettled.into());
    }
    if crate::shell::is_offline_env() {
        return Err(Error::Invalid("registry metadata is unavailable in offline mode"));
    }
    let results = parallel(&names, |name| lookup(client, name))?;
    client.metadata = names
        .into_iter()
        .zip(results)
        .fold(std::mem::take(&mut client.metadata), |memo, (name, data)| memo.with(name, data));
    Ok(())
}

fn lookup(client: &RegistryClient, name: &PackageName) -> Result<Packument, Error> {
    let registry = client.routes.of(name);
    if client.verbose {
        writeln!(io::stderr(), "metadata {name} via {}", registry.url.authority())?;
    }
    match fetch_packument(&client.http, name, &registry) {
        Err(RegistryError::NotFound { name, registry })
            if name.scope().is_some() && !client.routes.is_routed(&name) =>
        {
            Err(RegistryError::NotFoundUnrouted { name, registry }.into())
        }
        result => Ok(result?),
    }
}

pub(crate) fn populate(client: &RegistryClient, pins: &Pins) -> Result<usize, Error> {
    if pins.is_empty() {
        return Ok(0);
    }
    let cache = client.cache.as_ref().ok_or(fetch::Error::NoCache)?;
    let packages = fetch::pinned_packages(pins, &client.routes);
    let offline = crate::shell::is_offline_env();
    let results = parallel(&packages, |package| ensure_cached(client, cache, package, offline))?;
    Ok(results.into_iter().filter(|status| *status == FetchStatus::Downloaded).count())
}

fn ensure_cached(
    client: &RegistryClient,
    cache: &Cache,
    package: &Package,
    offline: bool,
) -> Result<FetchStatus, Error> {
    let status = if offline {
        cache
            .package(&package.integrity)
            .exists()
            .then_some(FetchStatus::Cached)
            .ok_or_else(|| Error::Offline(package.id.name.clone()))?
    } else {
        fetch(&client.http, cache, package, client.metadata.get(&package.id.name))?.1
    };
    if client.verbose {
        writeln!(io::stderr(), "{status:?} {}", package.id)?;
    }
    Ok(status)
}

// Keep concurrent requests bounded and deliver results in input order.
fn parallel<T: Sync, R: Send>(
    work: &[T],
    run: impl Fn(&T) -> Result<R, Error> + Sync,
) -> Result<Vec<R>, Error> {
    let size = work.len().div_ceil(4).max(1);
    thread::scope(|scope| {
        let tasks = work
            .chunks(size)
            .map(|items| scope.spawn(|| items.iter().map(&run).collect::<Result<Vec<_>, _>>()))
            .collect::<Vec<_>>();
        tasks
            .into_iter()
            .map(|task| task.join().unwrap_or(Err(Error::Invalid("registry worker failed"))))
            .collect::<Result<Vec<_>, _>>()
    })
    .map(|chunks| chunks.into_iter().flatten().collect())
}

pub(in crate::shell) fn fetch(
    http: &HttpPool,
    cache: &Cache,
    package: &Package,
    known: Option<&Packument>,
) -> Result<(PackageDir, FetchStatus), fetch::Error> {
    archive::store(cache, package, || download(http, package, known))
}

fn download(
    http: &HttpPool,
    package: &Package,
    known: Option<&Packument>,
) -> Result<ureq::BodyReader<'static>, fetch::Error> {
    let on_failure = |cause| download_error(package, cause);
    let (id, registry) = (&package.id, &package.registry);
    let fetched;
    let metadata = if let Some(data) = known {
        data
    } else {
        fetched = fetch_packument(http, &id.name, registry).map_err(on_failure)?;
        &fetched
    };
    let release = metadata
        .releases()
        .get(&id.version)
        .ok_or_else(|| on_failure(missing_release(package, metadata)))?;
    download_tarball(http, package, &release.tarball).map_err(on_failure)
}

fn missing_release(package: &Package, metadata: &Packument) -> RegistryError {
    let id = &package.id;
    if metadata.shasum_only().contains(&id.version) {
        LegacyShasum(id.clone()).into()
    } else {
        RegistryError::NoVersion { id: id.clone(), registry: package.registry.url.clone() }
    }
}
