#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
output=$(cargo run --quiet -- --synthetic)
printf '%s\n' "$output" | grep -F '"question":"Synthetic question?"'
printf '%s\n' "$output" | grep -F '"votes":3'
printf '%s\n' "$output" | grep -F '"text":"Synthetic message"'
printf '%s\n' "$output" | grep -F '"filename":"synthetic.txt"'
printf '%s\n' "$output" | grep -F '"owner":"not_logged_in"'
printf '%s\n' "$output" | grep -F '"bot":"not_logged_in"'
