#!/bin/bash
# Runs on the server, sent there by tools/deploy.sh: shows another version of the static site.
set -euo pipefail
cd "${RUANTI_ROOT:-/opt/ruanti}"
NEW=$1
OLD=$(basename "$(readlink site || true)")
rm -f .site && ln -s "sites/$NEW" .site && mv -T .site site
# Keep the one before, to go back to by hand: ln -sfn sites/<version> site
# shellcheck disable=SC2045 # we have made the names ourselves
for version in $(ls sites); do
  [ "$version" = "$NEW" ] || [ "$version" = "$OLD" ] || rm -rf "sites/$version"
done
echo "the site is now $NEW${OLD:+, before it was $OLD}"
