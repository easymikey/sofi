# Diagnostic codes

Select a code to see why sofi reported it and how to fix it. For an offline explanation, run `sofi explain CODE` (for example, `sofi explain SOFI0001`). Run `sofi explain --list` to see all codes in your installed version.

For process exit codes and JSON records, see [Exit codes and JSON output](../reference/errors.md).

| Code | Diagnostic |
| --- | --- |
| [SOFI0001](SOFI0001.md) | Invalid command arguments |
| [SOFI0002](SOFI0002.md) | Unknown diagnostic code |
| [SOFI0003](SOFI0003.md) | Command execution failed |
| [SOFI0100](SOFI0100.md) | File read failed |
| [SOFI0101](SOFI0101.md) | File write failed |
| [SOFI0102](SOFI0102.md) | Configuration changed during edit |
| [SOFI0103](SOFI0103.md) | Configuration edit locked |
| [SOFI0104](SOFI0104.md) | Symbolic link in output path |
| [SOFI0105](SOFI0105.md) | Required file missing |
| [SOFI0106](SOFI0106.md) | Input is not UTF-8 |
| [SOFI0107](SOFI0107.md) | Invalid Cargo manifest during config selection |
| [SOFI0108](SOFI0108.md) | Two configuration files found |
| [SOFI0109](SOFI0109.md) | Package missing from cache |
| [SOFI0200](SOFI0200.md) | Invalid TOML configuration |
| [SOFI0201](SOFI0201.md) | Cannot parse TOML for editing |
| [SOFI0202](SOFI0202.md) | Missing dependencies table |
| [SOFI0203](SOFI0203.md) | Generation setting without output |
| [SOFI0204](SOFI0204.md) | Incompatible bundle settings |
| [SOFI0205](SOFI0205.md) | Invalid bundle filename |
| [SOFI0206](SOFI0206.md) | Output path is not UTF-8 |
| [SOFI0207](SOFI0207.md) | Empty vendor directory |
| [SOFI0208](SOFI0208.md) | Vendor directory path is not UTF-8 |
| [SOFI0209](SOFI0209.md) | Vendor settings are not a table |
| [SOFI0210](SOFI0210.md) | Invalid vendor scan pattern |
| [SOFI0211](SOFI0211.md) | Dependency source missing |
| [SOFI0212](SOFI0212.md) | Expected a string setting |
| [SOFI0213](SOFI0213.md) | Conflicting dependency sources |
| [SOFI0214](SOFI0214.md) | Registry override without scoped version |
| [SOFI0215](SOFI0215.md) | Conflicting registry routes |
| [SOFI0216](SOFI0216.md) | Invalid named registry scope |
| [SOFI0217](SOFI0217.md) | Invalid package scope argument |
| [SOFI0218](SOFI0218.md) | Conflicting registry TLS policies |
| [SOFI0219](SOFI0219.md) | Dependencies value is not a table |
| [SOFI0220](SOFI0220.md) | Settings path blocked by a value |
| [SOFI0221](SOFI0221.md) | Configuration validation failed |
| [SOFI0230](SOFI0230.md) | Empty asset path |
| [SOFI0231](SOFI0231.md) | Absolute asset path |
| [SOFI0232](SOFI0232.md) | Parent step in asset path |
| [SOFI0240](SOFI0240.md) | Empty import base |
| [SOFI0241](SOFI0241.md) | Relative or malformed import base |
| [SOFI0242](SOFI0242.md) | Import base is the site root |
| [SOFI0243](SOFI0243.md) | Invalid import base character |
| [SOFI0250](SOFI0250.md) | Invalid npm package name |
| [SOFI0251](SOFI0251.md) | Invalid npm version range |
| [SOFI0252](SOFI0252.md) | No supported integrity digest |
| [SOFI0253](SOFI0253.md) | Incorrect integrity digest length |
| [SOFI0254](SOFI0254.md) | Conflicting integrity digests |
| [SOFI0255](SOFI0255.md) | Malformed package URL |
| [SOFI0256](SOFI0256.md) | Unsupported package URL origin |
| [SOFI0257](SOFI0257.md) | Unencrypted remote package URL |
| [SOFI0258](SOFI0258.md) | Registry URL contains a query or fragment |
| [SOFI0259](SOFI0259.md) | Credentials in package URL |
| [SOFI0300](SOFI0300.md) | Missing .npmrc variable |
| [SOFI0301](SOFI0301.md) | Unclosed .npmrc variable |
| [SOFI0302](SOFI0302.md) | Invalid expanded registry URL |
| [SOFI0303](SOFI0303.md) | Invalid .npmrc registry URL |
| [SOFI0304](SOFI0304.md) | Multiple .npmrc problems |
| [SOFI0310](SOFI0310.md) | Registry unreachable |
| [SOFI0311](SOFI0311.md) | Unknown registry certificate issuer |
| [SOFI0312](SOFI0312.md) | Registry certificate rejected |
| [SOFI0313](SOFI0313.md) | Package not found |
| [SOFI0314](SOFI0314.md) | Scoped package missing without a registry route |
| [SOFI0315](SOFI0315.md) | Registry access denied |
| [SOFI0316](SOFI0316.md) | Invalid registry package metadata |
| [SOFI0317](SOFI0317.md) | Pinned release unavailable |
| [SOFI0318](SOFI0318.md) | Legacy shasum without supported integrity |
| [SOFI0319](SOFI0319.md) | Tarball integrity mismatch |
| [SOFI0320](SOFI0320.md) | Unreadable package archive |
| [SOFI0321](SOFI0321.md) | Cache write failed |
| [SOFI0322](SOFI0322.md) | Cache directory unavailable |
| [SOFI0323](SOFI0323.md) | Tarball changed for a pinned version |
| [SOFI0400](SOFI0400.md) | No matching package version |
| [SOFI0401](SOFI0401.md) | Unreadable dependency requirement |
| [SOFI0402](SOFI0402.md) | Resolution search limit reached |
| [SOFI0410](SOFI0410.md) | Malformed advisory line |
| [SOFI0411](SOFI0411.md) | Security advisory for a resolved release |
| [SOFI0500](SOFI0500.md) | Generator input is unreadable |
| [SOFI0501](SOFI0501.md) | Generator cannot load pins |
| [SOFI0502](SOFI0502.md) | Two generator configurations |
| [SOFI0503](SOFI0503.md) | Generated output cannot be written |
| [SOFI0504](SOFI0504.md) | Symbolic link in generated output |
| [SOFI0505](SOFI0505.md) | Build script output failed |
| [SOFI0506](SOFI0506.md) | Invalid custom elements manifest |
| [SOFI0507](SOFI0507.md) | Missing Cargo output directory |
| [SOFI0508](SOFI0508.md) | Rename produces an invalid tag |
| [SOFI0509](SOFI0509.md) | Renamed tags collide |
| [SOFI0510](SOFI0510.md) | No custom elements in manifest |
| [SOFI0511](SOFI0511.md) | Element selection is empty |
| [SOFI0512](SOFI0512.md) | Generated code failed an internal check |
| [SOFI0513](SOFI0513.md) | Absolute placement path |
| [SOFI0514](SOFI0514.md) | Placement path is not UTF-8 |
| [SOFI0515](SOFI0515.md) | Parent component in placement |
| [SOFI0516](SOFI0516.md) | Empty placement path |
| [SOFI0517](SOFI0517.md) | Overlapping output placements |
| [SOFI0518](SOFI0518.md) | Existing file is not generated |
| [SOFI0519](SOFI0519.md) | Conflicting Cargo feature definitions |
| [SOFI0520](SOFI0520.md) | Conflicting file operations |
| [SOFI0521](SOFI0521.md) | Manifest description failed |
| [SOFI0522](SOFI0522.md) | Missing generation dependency pin |
| [SOFI0523](SOFI0523.md) | Generation pin outside requested range |
| [SOFI0524](SOFI0524.md) | Generation cache directory unavailable |
| [SOFI0525](SOFI0525.md) | Generation package missing from cache |
| [SOFI0526](SOFI0526.md) | Invalid library package JSON |
| [SOFI0527](SOFI0527.md) | Library package name mismatch |
| [SOFI0528](SOFI0528.md) | Missing in-package custom elements path |
| [SOFI0529](SOFI0529.md) | Feature printing requires the features layout |
| [SOFI0530](SOFI0530.md) | Module layout targets a Rust file |
| [SOFI0531](SOFI0531.md) | Module output has no directory name |
| [SOFI0532](SOFI0532.md) | Invalid generation configuration |
| [SOFI0533](SOFI0533.md) | Generation entries cannot be planned |
| [SOFI0601](SOFI0601.md) | Invalid generator package metadata |
| [SOFI0602](SOFI0602.md) | Duplicate element declaration |
| [SOFI0603](SOFI0603.md) | Invalid element tag |
| [SOFI0604](SOFI0604.md) | Invalid markup name |
| [SOFI0605](SOFI0605.md) | Tag unsupported by backend |
| [SOFI0606](SOFI0606.md) | Member name unsupported by backend |
| [SOFI0607](SOFI0607.md) | Invalid element dependency name |
| [SOFI0608](SOFI0608.md) | Undeclared element dependency |
| [SOFI0609](SOFI0609.md) | Unresolved member type |
| [SOFI0610](SOFI0610.md) | Dependency missing from package cache |
| [SOFI0611](SOFI0611.md) | Unused tag rename |
| [SOFI0612](SOFI0612.md) | Conflicting shortened Rust name |
| [SOFI0613](SOFI0613.md) | Unmatched tag glob |
| [SOFI0614](SOFI0614.md) | Non-generated output file retained |
| [SOFI0615](SOFI0615.md) | Empty tag glob |
| [SOFI0616](SOFI0616.md) | Invalid character in tag glob |
| [SOFI0617](SOFI0617.md) | Uppercase tag glob |
| [SOFI0618](SOFI0618.md) | Missing rename separator |
| [SOFI0619](SOFI0619.md) | Multiple rename wildcards |
| [SOFI0620](SOFI0620.md) | Unpaired rename wildcard |
| [SOFI0621](SOFI0621.md) | Question mark in rename pattern |
| [SOFI0622](SOFI0622.md) | Unused build data-attribute |
| [SOFI0701](SOFI0701.md) | Unknown custom element |
| [SOFI0702](SOFI0702.md) | Unknown element attribute |
| [SOFI0703](SOFI0703.md) | Invalid attribute value |
| [SOFI0704](SOFI0704.md) | Unknown element slot |
| [SOFI0705](SOFI0705.md) | No element libraries to lint |
| [SOFI0800](SOFI0800.md) | Vendor destination missing |
| [SOFI0801](SOFI0801.md) | Invalid vendor package version |
| [SOFI0802](SOFI0802.md) | Vendor asset not found |
| [SOFI0803](SOFI0803.md) | Bundle package identity missing |
| [SOFI0804](SOFI0804.md) | Configured vendor bundle missing |
| [SOFI0805](SOFI0805.md) | Unexpected file in vendor destination |
| [SOFI0806](SOFI0806.md) | Module dependency configured as bundle only |
| [SOFI0807](SOFI0807.md) | Vendor dependency metadata unavailable |
| [SOFI0808](SOFI0808.md) | Vendor paths differ only in case |
| [SOFI0809](SOFI0809.md) | Sync bundle destination missing |
| [SOFI0810](SOFI0810.md) | Browser package registry construction failed |
| [SOFI0811](SOFI0811.md) | Browser module tracing failed |
| [SOFI0812](SOFI0812.md) | Vendor destination cannot be resolved |
| [SOFI0820](SOFI0820.md) | Cargo build environment missing |
| [SOFI0821](SOFI0821.md) | Build library cannot be loaded |
| [SOFI0822](SOFI0822.md) | Browser module bundling failed |
| [SOFI0823](SOFI0823.md) | Invalid bundle build inputs |
| [SOFI0824](SOFI0824.md) | Bundle build path inaccessible |
| [SOFI0825](SOFI0825.md) | Bundle build I/O failed |
| [SOFI0826](SOFI0826.md) | Bundle fingerprint serialization failed |
| [SOFI0900](SOFI0900.md) | Registry override for a local folder |
| [SOFI0901](SOFI0901.md) | Registry override for an unscoped package |
| [SOFI0902](SOFI0902.md) | Missing library package name |
| [SOFI0903](SOFI0903.md) | Generation flags for a script package |
| [SOFI0904](SOFI0904.md) | Stored output for a script package |
| [SOFI0905](SOFI0905.md) | Added package absent from the resolution |
| [SOFI0906](SOFI0906.md) | Path libraries failed validation before fetch |
| [SOFI0907](SOFI0907.md) | No dependency entries to query or remove |
| [SOFI0908](SOFI0908.md) | No registry dependencies to check for updates |
| [SOFI0909](SOFI0909.md) | Removal target is not a dependency entry |
| [SOFI0910](SOFI0910.md) | Package not reachable from project dependencies |
| [SOFI0911](SOFI0911.md) | Update target is neither a dependency nor a pin |
| [SOFI0912](SOFI0912.md) | Remaining dependencies need an unpinned release |
| [SOFI0913](SOFI0913.md) | Invalid Cargo manifest during build script setup |
| [SOFI0914](SOFI0914.md) | Cargo build dependencies are not a table |
| [SOFI0915](SOFI0915.md) | Invalid Sofi build dependency declaration |
| [SOFI0916](SOFI0916.md) | Sofi build dependency name already in use |
| [SOFI0917](SOFI0917.md) | Sofi build dependency features are not an array |
| [SOFI0918](SOFI0918.md) | Unsupported config filename for build script setup |
| [SOFI0950](SOFI0950.md) | Generation job has no manifests |
| [SOFI0951](SOFI0951.md) | Missing generation output |
| [SOFI0952](SOFI0952.md) | Several manifests target one Rust file |
| [SOFI0953](SOFI0953.md) | Several manifests target one module directory |
| [SOFI0954](SOFI0954.md) | Manifest filename is not UTF-8 |
| [SOFI0955](SOFI0955.md) | Unresolvable symbolic link in output |
| [SOFI0956](SOFI0956.md) | Editor data overlaps another output |
| [SOFI0957](SOFI0957.md) | Generation flag requires explicit manifests |
| [SOFI0958](SOFI0958.md) | Invalid starter package name |
| [SOFI0959](SOFI0959.md) | Multiple build generation failures |
