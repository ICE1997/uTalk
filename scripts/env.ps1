# Use a project-local rustup installation if available.
$local = Join-Path $PSScriptRoot '..\.local'
if (Test-Path -LiteralPath "$local\cargo\bin\rustup.exe") {
  $env:CARGO_HOME = (Resolve-Path -LiteralPath "$local\cargo").Path
  $env:RUSTUP_HOME = (Resolve-Path -LiteralPath "$local\rustup").Path
  $env:Path = "$env:CARGO_HOME\bin;$env:Path"
}

# SQLCipher builds a vendored OpenSSL, whose Configure needs a native Windows
# perl (Git's MSYS perl is rejected). Prefer a project-local portable
# Strawberry Perl at .local\perl; otherwise an existing OPENSSL_SRC_PERL or
# the perl on PATH is used.
$perl = "$local\perl\perl\bin\perl.exe"
if (-not $env:OPENSSL_SRC_PERL -and (Test-Path -LiteralPath $perl)) {
  $env:OPENSSL_SRC_PERL = (Resolve-Path -LiteralPath $perl).Path
}
