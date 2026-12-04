$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

function Invoke-GateStep {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Title,
        [Parameter(Mandatory = $true)]
        [scriptblock]$Command
    )
    Write-Host "==> $Title" -ForegroundColor Cyan
    $global:LASTEXITCODE = 0
    & $Command
    if ($LASTEXITCODE -ne 0) {
        Write-Error "Gate failed at step '$Title' with exit code $LASTEXITCODE."
        exit $LASTEXITCODE
    }
}

try {
    Invoke-GateStep -Title "1/10 WCAG AA Contrast Audit (74 pairs)" -Command {
        python web/scripts/contrast.py web/src/styles/theme.css
    }

    Invoke-GateStep -Title "2/10 Frontend TypeScript Strict Check" -Command {
        npm --prefix web run typecheck
    }

    Invoke-GateStep -Title "3/10 Frontend Lint Strict Zero-Warning Check (oxlint)" -Command {
        npm --prefix web run lint
    }

    Invoke-GateStep -Title "4/10 Frontend Unit & Stateful Mock Contract Tests" -Command {
        npm --prefix web run test -- --run
    }

    Invoke-GateStep -Title "5/10 Frontend Single-Bundle Production Build (Vite 8 Rolldown)" -Command {
        npm --prefix web run build
    }

    Write-Host "==> 6/10 Verify Strict Single JS + Single CSS Bundle & __CSP_NONCE__ Template" -ForegroundColor Cyan
    $assetsDir = Join-Path $repoRoot "web/dist/assets"
    $indexHtmlPath = Join-Path $repoRoot "web/dist/index.html"
    if (-not (Test-Path -Path $assetsDir -PathType Container)) {
        Write-Error "Missing build output directory: $assetsDir"
        exit 1
    }
    if (-not (Test-Path -Path $indexHtmlPath -PathType Leaf)) {
        Write-Error "Missing build HTML entry: $indexHtmlPath"
        exit 1
    }
    $jsFiles = @(Get-ChildItem -Path $assetsDir -Filter "*.js" -File -Recurse)
    $cssFiles = @(Get-ChildItem -Path $assetsDir -Filter "*.css" -File -Recurse)
    if ($jsFiles.Count -ne 1 -or $cssFiles.Count -ne 1) {
        Write-Error "Single-bundle contract violated in web/dist/assets: expected 1 .js and 1 .css file, found $($jsFiles.Count) .js and $($cssFiles.Count) .css."
        exit 1
    }
    $indexHtml = Get-Content -Path $indexHtmlPath -Raw -Encoding UTF8
    if ($indexHtml -notmatch "__CSP_NONCE__") {
        Write-Error "CSP Nonce contract violated: web/dist/index.html is missing __CSP_NONCE__ placeholder."
        exit 1
    }
    $scriptTags = [regex]::Matches($indexHtml, "<script\b[^>]*>", [System.Text.RegularExpressions.RegexOptions]::IgnoreCase)
    if ($scriptTags.Count -lt 1) {
        Write-Error "CSP Nonce contract violated: web/dist/index.html contains zero <script> tags."
        exit 1
    }
    foreach ($tag in $scriptTags) {
        if ($tag.Value -notmatch 'nonce="__CSP_NONCE__"') {
            Write-Error "CSP Nonce contract violated: found <script> tag without nonce=`"__CSP_NONCE__`": $($tag.Value)"
            exit 1
        }
    }
    Write-Host "    Verified: $($jsFiles[0].Name) + $($cssFiles[0].Name) + $($scriptTags.Count) nonced <script> tag(s)" -ForegroundColor Green

    Invoke-GateStep -Title "7/10 Rust Format Check (cargo fmt --check)" -Command {
        cargo fmt --check
    }

    Invoke-GateStep -Title "8/10 Rust Clippy Strict Lint (--all-targets -D warnings)" -Command {
        cargo clippy --all-targets -- -D warnings
    }

    Invoke-GateStep -Title "9/10 Rust Embedded Single-Binary Build (pilot-gate --features embed-assets)" -Command {
        cargo build --bin pilot-gate --features embed-assets
    }

    Invoke-GateStep -Title "10/10 Rust Unit & Integration Test Suite" -Command {
        cargo test
    }

    Write-Host "==> All Pilot Gate verification steps passed!" -ForegroundColor Green
}
finally {
    Pop-Location
}
