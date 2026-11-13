#!/bin/sh
# Style gate: no imperative constructs in crate sources. See sofi-briefs/STYLE.md.
# Exempt: lines ending with `// style: <reason>`, files starting with `// style: legacy`.
cd "$(dirname "$0")/.." || exit 2
pattern='\bfor\b.*\bin\b|\bwhile |\bloop \{|\blet mut |\.push\('
hits=$(rg -n --no-heading --glob 'crates/*/src/**/*.rs' -e "$pattern" crates |
  awk '
    {
      split($0, p, ":")
      file = p[1]; num = p[2]
      text = substr($0, length(file) + length(num) + 3)
      if (text ~ /\/\/ style: .+$/) next
      if (!(file in legacy)) { getline first < file; close(file); legacy[file] = (first == "// style: legacy") }
      if (legacy[file]) next
      rule = "for-in"
      if (text ~ /let mut /) rule = "let mut"
      else if (text ~ /\.push\(/) rule = ".push("
      else if (text ~ /while /) rule = "while"
      else if (text ~ /loop \{/) rule = "loop"
      print file ":" num ": " rule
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
# Size: no hand-written source file above 1600 lines.
long=$(find crates/*/src crates/*/tests -name '*.rs' -not -path '*/tests/generated/*' -exec wc -l {} + |
  awk '$2 != "total" && $1 > 1600 { print $2 ": " $1 " lines, over 1600" }')
hits=$(printf '%s\n%s\n%s\n%s\n' "$hits" "$tests" "$inline" "$long" | sed '/^$/d')
if [ -n "$hits" ]; then
  printf '%s\n' "$hits"
  printf 'style: %s violation(s)\n' "$(printf '%s\n' "$hits" | wc -l | tr -d ' ')"
  exit 1
fi
echo "style: ok"
