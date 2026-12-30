#!/usr/bin/env bash
# LinkedIn-specific PII scanner for tracked git files.
# Scans for LinkedIn profile URNs, member IDs, real names in docs,
# hardcoded session tokens, and other LinkedIn-specific PII patterns.
#
# Usage: ./scripts/linkedin-pii-scan.sh [--diff]
#   No args: scans all tracked files
#   --diff:  scans only staged + unstaged changes (for pre-commit)
#
# Exit code: 0 = clean, 1 = findings, 2 = the scan itself failed
#
# Works with the bash 3.2 that macOS comes with, and needs only git and grep.

set -euo pipefail

# Compare bytes: in a UTF-8 locale a line with a broken character never matches.
export LC_ALL=C

FINDINGS=0
RED='\033[0;31m'
YELLOW='\033[0;33m'
GREEN='\033[0;32m'
NC='\033[0m'

# What to scan: the whole repo, without gitignored directories and binary files
SCAN_SCOPE=(':(top)')
for dir in secrets extracted decompiled analysis reports har target; do
    SCAN_SCOPE+=(":(top,exclude)$dir/")
done
for extension in apk xapk png jpg gif ico woff ttf lock; do
    SCAN_SCOPE+=(":(top,exclude)*.$extension")
done

# The three functions below read grep's exit code 1 (no match) as fine. A code
# above 1 means the search failed; then the script stops instead of passing.

# Search the tracked files. Prints "path:line:text".
in_files() {
    git grep -n --no-color -E -e "$1" -- "${SCAN_SCOPE[@]}" || [ $? -eq 1 ] || return 2
}

# Search the added lines of the diff.
in_diff() {
    echo "$ADDED_LINES" | grep -E -e "$1" || [ $? -eq 1 ] || return 2
}

# Drop hits that match a pattern. Takes grep options before the pattern.
without() {
    grep -vE "$@" || [ $? -eq 1 ] || return 2
}

scan_content() {
    local label="$1"
    local input_mode="$2"  # "files" or "diff"

    # --- Pattern 1: LinkedIn profile URNs (fsd_profile, fs_miniProfile, member) ---
    # Matches actual encoded profile IDs like ACoAABxxxxxx...
    # Excludes placeholder patterns and code that constructs URNs dynamically
    local urn_pattern='urn:li:(fsd_profile|fs_miniProfile|member):[A-Za-z0-9_-]{10,}'
    local hits
    if [ "$input_mode" = "files" ]; then
        hits=$(in_files "$urn_pattern" | without '(\.rs:|Cargo\.).*urn:li:(fsd_profile|fs_miniProfile):\{' | without 'replace\(|format!\(|urn:li:fsd_profile:\.\.\.')
    else
        hits=$(in_diff "$urn_pattern" | without 'replace\(|format!\(')
    fi
    if [ -n "$hits" ]; then
        echo -e "${RED}HIGH${NC}  LinkedIn Profile URN"
        echo "$hits" | while IFS= read -r line; do
            echo "  $line"
        done
        FINDINGS=$((FINDINGS + 1))
    fi

    # --- Pattern 2: LinkedIn member numeric IDs ---
    # Bare numeric member IDs (6-10 digits) near LinkedIn context
    if [ "$input_mode" = "files" ]; then
        hits=$(in_files 'member[_:]?[[:space:]]*:?[[:space:]]*[0-9]{6,10}' | without '(\.rs:|\.toml:).*member' | without -i 'example|placeholder|test')
    else
        hits=$(in_diff 'member[_:]?[[:space:]]*:?[[:space:]]*[0-9]{6,10}' | without -i 'example|placeholder')
    fi
    if [ -n "$hits" ]; then
        echo -e "${RED}HIGH${NC}  LinkedIn Member Numeric ID"
        echo "$hits" | while IFS= read -r line; do
            echo "  $line"
        done
        FINDINGS=$((FINDINGS + 1))
    fi

    # --- Pattern 3: li_at session cookie values ---
    # AQE... pattern with 200+ chars
    if [ "$input_mode" = "files" ]; then
        hits=$(in_files 'AQE[A-Za-z0-9_-]{50,}' | without '\.rs:.*"AQE')
    else
        hits=$(in_diff 'AQE[A-Za-z0-9_-]{50,}')
    fi
    if [ -n "$hits" ]; then
        echo -e "${RED}CRITICAL${NC}  li_at Session Cookie Value"
        echo "$hits" | while IFS= read -r line; do
            echo "  ${line:0:80}..."
        done
        FINDINGS=$((FINDINGS + 1))
    fi

    # --- Pattern 4: JSESSIONID values ---
    # ajax: followed by 16-20 digit number
    if [ "$input_mode" = "files" ]; then
        hits=$(in_files 'ajax:[0-9]{16,20}' | without '\.rs:.*ajax:\{|generate_jsessionid|format!|ajax:\{19')
    else
        hits=$(in_diff 'ajax:[0-9]{16,20}' | without 'generate_jsessionid|format!')
    fi
    if [ -n "$hits" ]; then
        echo -e "${RED}HIGH${NC}  JSESSIONID Value"
        echo "$hits" | while IFS= read -r line; do
            echo "  $line"
        done
        FINDINGS=$((FINDINGS + 1))
    fi

    # --- Pattern 5: LinkedIn conversation/message URNs with encoded IDs ---
    if [ "$input_mode" = "files" ]; then
        hits=$(in_files 'urn:li:msg_(conversation|message|messagingParticipant):[^[:space:]"]{20,}' | without '\.rs:')
    else
        hits=$(in_diff 'urn:li:msg_(conversation|message):[^[:space:]"]{20,}')
    fi
    if [ -n "$hits" ]; then
        echo -e "${YELLOW}MEDIUM${NC}  LinkedIn Message/Conversation URN"
        echo "$hits" | while IFS= read -r line; do
            echo "  $line"
        done
        FINDINGS=$((FINDINGS + 1))
    fi

    # --- Pattern 6: Real person names near LinkedIn context ---
    # Look for firstName/lastName JSON patterns with actual values (not code)
    if [ "$input_mode" = "files" ]; then
        hits=$(in_files '"(firstName|lastName)"[[:space:]]*:[[:space:]]*"[A-Z][a-z]+' | without '\.rs:|test|example|placeholder|mock|dummy')
    else
        hits=$(in_diff '"(firstName|lastName)"[[:space:]]*:[[:space:]]*"[A-Z][a-z]+' | without 'test|example')
    fi
    if [ -n "$hits" ]; then
        echo -e "${RED}HIGH${NC}  Real Person Name (firstName/lastName in JSON)"
        echo "$hits" | while IFS= read -r line; do
            echo "  $line"
        done
        FINDINGS=$((FINDINGS + 1))
    fi

    # --- Pattern 7: publicIdentifier / vanity URL slugs with real values ---
    if [ "$input_mode" = "files" ]; then
        hits=$(in_files '"publicIdentifier"[[:space:]]*:[[:space:]]*"[a-z][-a-z0-9]{2,}' | without '\.rs:|test|example|placeholder')
    else
        hits=$(in_diff '"publicIdentifier"[[:space:]]*:[[:space:]]*"[a-z][-a-z0-9]{2,}')
    fi
    if [ -n "$hits" ]; then
        echo -e "${RED}HIGH${NC}  LinkedIn Public Identifier (vanity URL)"
        echo "$hits" | while IFS= read -r line; do
            echo "  $line"
        done
        FINDINGS=$((FINDINGS + 1))
    fi

    # --- Pattern 8: Occupation/headline with real company names ---
    if [ "$input_mode" = "files" ]; then
        hits=$(in_files '"occupation"[[:space:]]*:[[:space:]]*"[A-Z][^"]{10,}' | without '\.rs:|test|example|placeholder')
    else
        hits=$(in_diff '"occupation"[[:space:]]*:[[:space:]]*"[A-Z][^"]{10,}')
    fi
    if [ -n "$hits" ]; then
        echo -e "${YELLOW}MEDIUM${NC}  Real Occupation/Headline"
        echo "$hits" | while IFS= read -r line; do
            echo "  $line"
        done
        FINDINGS=$((FINDINGS + 1))
    fi
}

# Main
echo "=== LinkedIn PII Scan ==="
echo ""

if [ "${1:-}" = "--diff" ]; then
    DIFF_CONTENT=$(git diff --cached && git diff) || exit 2
    if [ -z "$DIFF_CONTENT" ]; then
        echo -e "${GREEN}PASS${NC} -- no staged or unstaged changes to scan."
        exit 0
    fi
    ADDED_LINES=$(echo "$DIFF_CONTENT" | grep -E '^\+' || [ $? -eq 1 ])
    scan_content "diff" "diff"
else
    scan_content "tracked files" "files"
fi

echo ""
if [ "$FINDINGS" -gt 0 ]; then
    echo -e "${RED}FAIL${NC} -- $FINDINGS pattern(s) matched. Review findings above."
    exit 1
else
    echo -e "${GREEN}PASS${NC} -- no LinkedIn-specific PII found in tracked files."
    exit 0
fi
