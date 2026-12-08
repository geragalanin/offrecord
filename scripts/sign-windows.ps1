# Signs one file with Azure Artifact Signing. Tauri's bundler runs it for
# each executable of the Windows release (scripts/release-windows.sh): the
# helpers, the app, the uninstaller and the installer.
#
# Environment, set up by the release workflow:
#   SIGNTOOL                   signtool.exe from the Windows SDK
#   ARTIFACT_SIGNING_DLIB      Azure.CodeSigning.Dlib.dll from the
#                              Microsoft.ArtifactSigning.Client package
#   ARTIFACT_SIGNING_METADATA  metadata.json: endpoint, account, profile
#   AZURE_TENANT_ID, AZURE_CLIENT_ID, AZURE_CLIENT_SECRET
#                              the service principal allowed to sign
param([Parameter(Mandatory = $true)][string] $File)

$ErrorActionPreference = 'Stop'
foreach ($name in 'SIGNTOOL', 'ARTIFACT_SIGNING_DLIB', 'ARTIFACT_SIGNING_METADATA') {
    if (-not [Environment]::GetEnvironmentVariable($name)) { throw "$name is not set." }
}
& $env:SIGNTOOL sign /v /fd SHA256 /tr 'http://timestamp.acs.microsoft.com' /td SHA256 `
    /dlib $env:ARTIFACT_SIGNING_DLIB /dmdf $env:ARTIFACT_SIGNING_METADATA $File
if ($LASTEXITCODE -ne 0) { throw "signtool could not sign $File (exit code $LASTEXITCODE)." }
