@echo off
cd /d "%~dp0"
rem Runs Lumen from the source code (a quick, unoptimised-ish build) - handy while testing changes.
cargo run -p lumen-app %*
