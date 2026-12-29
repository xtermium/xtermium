#!/bin/sh
# The whole pipeline by hand: builds a nightly of main now, waits for it to publish, then starts
# the package updates that otherwise wait for their hourly check (the Scoop bucket, the Homebrew
# tap, the AUR). Needs gh, signed in to an account that may start workflows in those repositories.
#   sh scripts/pipeline.sh            the nightly, then the packages
#   sh scripts/pipeline.sh packages   only the packages (after a release, or a nightly already out;
#                                     winget and Chocolatey take releases only, so they start here)
set -eu

if [ "${1:-}" != packages ]; then
  gh workflow run nightly.yml -R xtermium/xtermium --ref main
  sleep 10 # the run takes a moment to be listed
  run=$(gh run list -R xtermium/xtermium -w nightly.yml -e workflow_dispatch -L 1 --json databaseId -q '.[0].databaseId')
  echo "nightly: https://github.com/xtermium/xtermium/actions/runs/$run"
  gh run watch "$run" -R xtermium/xtermium > /dev/null
  # Not the run's own result: that is a failure too when only a free Mac was missing (nightly.yml).
  test "$(gh run view "$run" -R xtermium/xtermium --json jobs -q '.jobs[] | select(.name == "publish") | .conclusion')" = success \
    || { echo "nightly: not published"; exit 1; }
  echo "nightly: published"
else
  gh workflow run winget.yml -R xtermium/packages
  gh workflow run choco.yml -R xtermium/packages
fi

gh workflow run excavator.yml -R xtermium/scoop
gh workflow run bump.yml -R xtermium/homebrew-tap
gh workflow run aur.yml -R xtermium/packages
echo "packages: started (Scoop, Homebrew, AUR$([ "${1:-}" = packages ] && echo ', winget, Chocolatey'))"
