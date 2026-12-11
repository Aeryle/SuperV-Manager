#!/usr/bin/env bash
# Copies the pictures the READMEs use out of a screenshot tour.
#
#   super-v-manager.exe --demo --screenshot tour-en
#   super-v-manager.exe --demo --language fr --screenshot tour-fr
#   tools/readme-images.sh tour-en en
#   tools/readme-images.sh tour-fr fr
set -euo pipefail

tour=${1:?usage: readme-images.sh <folder of a screenshot tour> <en|fr>}
language=${2:?usage: readme-images.sh <folder of a screenshot tour> <en|fr>}
out="$(cd "$(dirname "$0")/.." && pwd)/docs/images/$language"
mkdir -p "$out"

# The view of the tour, and what the READMEs call its picture.
while read -r view name; do
    cp "$tour/$view.png" "$out/$name.png"
    echo "$out/$name.png"
done <<'VIEWS'
03-vm-overview overview
02-folder folders
24-new-vm-easy-ubuntu easy-setup
18-console-typing console
08-vm-files files
10-dialog-gpu gpu
28-folder-switch switches
26-templates templates
15-light-vm light
VIEWS
