#!/usr/bin/env bash
# Generate the contribution graph and optionally commit it.
# Called by action.yml with inputs passed in environment variables.
set -euo pipefail

args=("$INPUT_FILE" -o "$OUTPUT" -t "$THEME")
if [ -n "${FORMAT:-}" ]; then
  args+=(-f "$FORMAT")
fi
if [ -n "${EXTRA_ARGS:-}" ]; then
  # Split on whitespace; values here never need spaces (e.g. --fps 24 --invert).
  read -r -a extra <<< "$EXTRA_ARGS"
  args+=("${extra[@]}")
fi

out="$(mktemp)"
gif-to-contribution "${args[@]}" > "$out"

# The tool prints the README Markdown; pull the image lines and their paths out of it.
images="$(grep '^!\[' "$out" || true)"
files="$(printf '%s\n' "$images" | sed -n 's/^!\[[^]]*\](\([^)#]*\).*/\1/p')"
if [ -z "$files" ]; then
  echo "::error::gif-to-contribution did not report any output files"
  exit 1
fi
first="$(printf '%s\n' "$files" | head -n 1)"
{
  echo "markdown<<G2C_EOF"
  printf '%s\n' "$images"
  echo "G2C_EOF"
  echo "files<<G2C_EOF"
  printf '%s\n' "$files"
  echo "G2C_EOF"
  echo "format=${first##*.}"
} >> "$GITHUB_OUTPUT"

{
  echo "### Contribution graph"
  echo
  echo "Generated $(printf '%s\n' "$files" | wc -l | tr -d ' ') file(s) from \`$INPUT_FILE\`. Add this to your README:"
  echo
  echo '```markdown'
  printf '%s\n' "$images"
  echo '```'
} >> "$GITHUB_STEP_SUMMARY"

if [ "${COMMIT:-false}" != "true" ]; then
  exit 0
fi
git config user.name "github-actions[bot]"
git config user.email "41898282+github-actions[bot]@users.noreply.github.com"
list=()
while IFS= read -r f; do list+=("$f"); done <<< "$files"
git add -- "${list[@]}"
if git diff --cached --quiet; then
  echo "The contribution graph is unchanged; nothing to commit."
  exit 0
fi
git commit -q -m "$COMMIT_MESSAGE"
if ! git symbolic-ref -q HEAD >/dev/null; then
  echo "::warning::Not on a branch (detached HEAD), so the commit was not pushed."
  exit 0
fi
git push -q origin HEAD
echo "Committed and pushed: $(printf '%s ' "${list[@]}")"
