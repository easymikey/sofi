#!/bin/sh
# Style gate: no imperative constructs in crate sources. See sofi-briefs/STYLE.md.
cd "$(dirname "$0")/.." || exit 2
# Exempt: the `mut` of a Dioxus `use_signal` binding (the README example is verbatim).
# Text inside `quote! { ... }` is generated code, not a call: skipped by brace depth (strings and chars blanked first).
hits=$(rg -n --no-heading --glob 'crates/*/src/**/*.rs' -e '.' crates |
  awk '
    {
      split($0, p, ":")
      file = p[1]; num = p[2]
      text = substr($0, length(file) + length(num) + 3)
      if (file != cur) { cur = file; depth = 0 }
      code = text
      gsub(/"([^"\\]|\\.)*"/, "\"\"", code)
      gsub(/\x27([^\x27\\]|\\.)\x27/, "c", code)
      sub(/\/\/.*/, "", code)
      inside = depth > 0
      if (!inside && code ~ /quote! *\{/) { inside = 1; sub(/^.*quote! */, "", code) }
      if (inside) {
        o = gsub(/\{/, "{", code); c = gsub(/\}/, "}", code)
        depth += o - c
        if (depth < 0) depth = 0
        next
      }
      if (code ~ /use_signal\(/) next
      rule = ""
      if (code ~ /(^|[^A-Za-z0-9_])let mut /) rule = "let mut"
      else if (code ~ /\.push\(/) rule = ".push("
      else if (code ~ /(^|[^A-Za-z0-9_])while /) rule = "while"
      else if (code ~ /(^|[^A-Za-z0-9_])loop \{/) rule = "loop"
      else if (code ~ /(^|[^A-Za-z0-9_])for .*[^A-Za-z0-9_]in([^A-Za-z0-9_]|$)/) rule = "for-in"
      if (rule != "") print file ":" num ": " rule
    }')
# Tests (STYLE 24, 25): no control flow, no panics; checked-in generated files excluded.
flow=$(rg -n --no-heading --glob 'crates/*/tests/**/*.rs' --glob '!crates/*/tests/generated/**' --glob '!crates/*/tests/fixtures/**' -e '.' crates |
  awk '
    {
      split($0, p, ":")
      text = substr($0, length(p[1]) + length(p[2]) + 3)
      gsub(/"([^"\\]|\\.)*"/, "\"\"", text)
      sub(/\/\/.*/, "", text)
      if (text ~ /^[ \t]*(unsafe )?impl[ <]/) next
      if (text ~ /(^|[^A-Za-z0-9_])(if|else|match|for|while|loop)([^A-Za-z0-9_]|$)/) print p[1] ":" p[2] ": control flow in a test"
    }')
panics=$(rg -n --no-heading --glob 'crates/*/tests/**/*.rs' --glob '!crates/*/tests/generated/**' --glob '!crates/*/tests/fixtures/**' \
  -e 'panic!|\.unwrap\(\)|\.expect\(|unreachable!|clippy::(panic|unwrap_used|expect_used)\b' crates |
  sed 's/^\([^:]*:[0-9]*\):.*/\1: panic in a test/')
tests=$(printf '%s\n%s\n' "$flow" "$panics")
# Inline test modules (STYLE 24): from the column-0 `mod tests {` (under `#[cfg(test)]`) to the end of the file
# (test modules sit at the end of each file).
inline=$(rg -n --no-heading --glob 'crates/*/src/**/*.rs' -e '.' crates |
  awk '
    {
      split($0, p, ":")
      file = p[1]; num = p[2]
      text = substr($0, length(file) + length(num) + 3)
      if (file != cur) { cur = file; on = 0 }
      if (text ~ /^mod tests \{/) on = 1
      if (!on) next
      gsub(/"([^"\\]|\\.)*"/, "\"\"", text)
      sub(/\/\/.*/, "", text)
      if (text ~ /^[ \t]*(unsafe )?impl[ <]/) next
      if (text ~ /(^|[^A-Za-z0-9_-])(if|else|match|for|while|loop)([^A-Za-z0-9_-]|$)/) print file ":" num ": control flow in an inline test"
    }')
# Sources may not assert (panic_in_result_fn is allowed for tests); same test-module cut-off as above. The generated-* crates are test crates.
asserts=$(rg -n --no-heading --glob 'crates/*/src/**/*.rs' --glob '!crates/generated-*/**' -e '.' crates |
  awk '
    {
      split($0, p, ":")
      file = p[1]; num = p[2]
      text = substr($0, length(file) + length(num) + 3)
      if (file != cur) { cur = file; on = (file ~ /_cases\.rs$/) }  # `_cases.rs` files are test-only modules
      if (text ~ /^mod tests \{/) on = 1
      if (on) next
      gsub(/"([^"\\]|\\.)*"/, "\"\"", text)
      sub(/\/\/.*/, "", text)
      if (text ~ /(^|[^A-Za-z0-9_])(debug_)?assert(_eq|_ne)?!/) print file ":" num ": assert in a source"
    }')
# The functional core does no IO: only files/ and packages/ of sofi-core touch the disk, environment or processes.
io=$(rg -n --no-heading --glob 'crates/{sofi-core,sofi-maud,sofi-dioxus,sofi-leptos}/src/**/*.rs' \
  --glob '!crates/sofi-core/src/{files,packages}.rs' --glob '!crates/sofi-core/src/{files,packages}/*.rs' \
  -e 'std::fs::|\bfs::[a-z_]+\(|File::(open|create)|\.(exists|try_exists|is_file|is_dir|read_dir|canonicalize)\(\)|env::(var|vars|var_os|current_dir|temp_dir)\b|Command::new|Resolver(Generic)?::new' crates |
  sed 's/^\([^:]*:[0-9]*\):.*/\1: IO outside the files and packages modules/')
# The dependency cores of the CLI are pure: the shell does the IO.
cores=$(rg -n --no-heading \
  --glob 'crates/sofi/src/bin/sofi/dependencies/{types,program,resolve,project,fetch,add,update,remove,init,registry,npmrc}.rs' \
  -e 'std::fs|std::env|\bureq\b|\bstdout\b|\b(Instant|SystemTime)\b' crates |
  sed 's/^\([^:]*:[0-9]*\):.*/\1: IO in a dependency core, the shell does it/')
# Size: no hand-written source file above 1600 lines.
long=$(find crates/*/src crates/*/tests -name '*.rs' -not -path '*/tests/generated/*' -exec wc -l {} + |
  awk '$2 != "total" && $1 > 1600 { print $2 ": " $1 " lines, over 1600" }')
hits=$(printf '%s\n%s\n%s\n%s\n%s\n%s\n%s\n' "$hits" "$tests" "$inline" "$asserts" "$io" "$cores" "$long" | sed '/^$/d')
if [ -n "$hits" ]; then
  printf '%s\n' "$hits"
  printf 'style: %s violation(s)\n' "$(printf '%s\n' "$hits" | wc -l | tr -d ' ')"
  exit 1
fi
echo "style: ok"
