#!/bin/sh
# Style gate for what clippy cannot check: `for`/`while`/`loop`/`let mut`, control flow in tests,
# file size. Everything else (mutating collection methods, panics, asserts, IO) is in the `clippy.toml` files and `[workspace.lints.clippy]`. See sofi-briefs/STYLE.md.
cd "$(dirname "$0")/.." || exit 2
# Exempt: the `mut` of a Dioxus `use_signal` binding (the README example is verbatim), and a
# `let mut` whose line says why after `// mut:` (an API that changes a value only through `&mut`).
# Text inside `quote! { ... }` is generated code, not a call: skipped by brace depth (strings and chars blanked first).
source_violations=$(rg -n --no-heading --glob 'crates/*/src/**/*.rs' -e '.' crates |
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
      if (text ~ /\/\/ mut: /) next
      rule = ""
      if (code ~ /(^|[^A-Za-z0-9_])let mut /) rule = "let mut"
      else if (code ~ /(^|[^A-Za-z0-9_])while /) rule = "while"
      else if (code ~ /(^|[^A-Za-z0-9_])loop \{/) rule = "loop"
      else if (code ~ /(^|[^A-Za-z0-9_])for .*[^A-Za-z0-9_]in([^A-Za-z0-9_]|$)/) rule = "for-in"
      if (rule != "") print file ":" num ": " rule
    }')
# Tests (STYLE 24): no control flow; checked-in generated files excluded.
integration_violations=$(rg -n --no-heading --glob 'crates/*/tests/**/*.rs' --glob 'tests/*.rs' --glob 'tests/*/common/*.rs' --glob '!crates/*/tests/**/generated/**' --glob '!crates/*/tests/fixtures/**' -e '.' crates tests |
  awk '
    {
      split($0, p, ":")
      text = substr($0, length(p[1]) + length(p[2]) + 3)
      gsub(/"([^"\\]|\\.)*"/, "\"\"", text)
      sub(/\/\/.*/, "", text)
      if (text ~ /^[ \t]*(unsafe )?impl[ <]/) next
      if (text ~ /(^|[^A-Za-z0-9_])(if|else|match|for|while|loop)([^A-Za-z0-9_]|$)/) print p[1] ":" p[2] ": control flow in a test"
    }')
# Inline test modules (STYLE 24): from the column-0 `mod tests {` (under `#[cfg(test)]`) to the end of the file
# (test modules sit at the end of each file).
inline_violations=$(rg -n --no-heading --glob 'crates/*/src/**/*.rs' -e '.' crates |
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
# Size: no hand-written source file above 1600 lines.
oversized_files=$(find crates/*/src crates/*/tests tests -name '*.rs' -not -path 'tests/compile/*' -not -path '*/generated/*' -exec wc -l {} + |
  awk '$2 != "total" && $1 > 1600 { print $2 ": " $1 " lines, over 1600" }')
violations=$(printf '%s\n%s\n%s\n%s\n' "$source_violations" "$integration_violations" "$inline_violations" "$oversized_files" | sed '/^$/d')
if [ -n "$violations" ]; then
  printf '%s\n' "$violations"
  printf 'style: %s violation(s)\n' "$(printf '%s\n' "$violations" | wc -l | tr -d ' ')"
  exit 1
fi
echo "style: ok"
