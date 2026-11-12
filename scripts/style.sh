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
tests=$(rg -n --no-heading --glob 'crates/*/tests/*.rs' --glob 'crates/*/tests/common/*.rs' \
  -e '^\s*(if |match |for |while |loop |\} else)|\bif let\b|panic!|\.unwrap\(\)|\.expect\(|unreachable!|clippy::(panic|unwrap_used|expect_used)\b' crates |
  sed 's/^\([^:]*:[0-9]*\):.*/\1: control flow or panic in a test/')
# Size: no hand-written source file above 1600 lines.
long=$(find crates/*/src crates/*/tests -name '*.rs' -not -path '*/tests/generated/*' -exec wc -l {} + |
  awk '$2 != "total" && $1 > 1600 { print $2 ": " $1 " lines, over 1600" }')
hits=$(printf '%s\n%s\n%s\n' "$hits" "$tests" "$long" | sed '/^$/d')
if [ -n "$hits" ]; then
  printf '%s\n' "$hits"
  printf 'style: %s violation(s)\n' "$(printf '%s\n' "$hits" | wc -l | tr -d ' ')"
  exit 1
fi
echo "style: ok"
