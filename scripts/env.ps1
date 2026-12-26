# Use a project-local rustup installation if available.
$local = Join-Path $PSScriptRoot '..\.local'
if (Test-Path -LiteralPath "$local\cargo\bin\rustup.exe") {
  $env:CARGO_HOME = (Resolve-Path -LiteralPath "$local\cargo").Path
  $env:RUSTUP_HOME = (Resolve-Path -LiteralPath "$local\rustup").Path
  $env:Path = "$env:CARGO_HOME\bin;$env:Path"
}
