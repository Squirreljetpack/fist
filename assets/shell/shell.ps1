function $${Z_NAME} {
    $__fist_args = @($args)
    if ($__fist_args.Count -eq 1 -and (Test-Path -LiteralPath $__fist_args[0] -PathType Container)) {
        if ($__fist_args[0] -ne '.' -and $__fist_args[0] -ne './') {
            Set-Location -LiteralPath $__fist_args[0]
            return
        }
    }

    $__fist_target = $null
    if ($__fist_args.Count -eq 2 -and (Test-Path -LiteralPath $__fist_args[0] -PathType Container)) {
        if ($__fist_args[1] -eq '.' -or $__fist_args[1] -eq './') {
            $__fist_target = $__fist_args[0]
            $__fist_args = @($__fist_args[1])
        }
    }

    $__fist_last = if ($__fist_args.Count -gt 0) { $__fist_args[$__fist_args.Count - 1] } else { '' }
    $__fist_pushed = $false
    try {
        if ($__fist_target) {
            Push-Location -LiteralPath $__fist_target -ErrorAction Stop
            $__fist_pushed = $true
        }
        switch ($__fist_last) {
            '.' {
                $__fist_results = (& '$${BINARY_PATH}' '::' $${Z_DOT_ARGS} --cd -- @__fist_args)
            }
            './' {
                $__fist_results = (& '$${BINARY_PATH}' '::' $${Z_SLASH_ARGS} --cd -- @__fist_args)
            }
            default {
                $__fist_results = (& '$${BINARY_PATH}' ':dir' $${Z_DIR_ARGS} --cd "--initial-input=$env:FS_INITIAL_INPUT" -- @__fist_args)
            }
        }
        $__fist_status = $LASTEXITCODE
    } finally {
        if ($__fist_pushed) {
            Pop-Location
        }
    }

    if ($__fist_status -ne 0) {
        $global:LASTEXITCODE = $__fist_status
        return
    }

    $__fist_line = ($__fist_results | Select-Object -First 1)
    if ([string]::IsNullOrEmpty($__fist_line)) {
        return
    }

    if (Test-Path -LiteralPath $__fist_line -PathType Container) {
        Set-Location -LiteralPath $__fist_line
    } else {
        Write-Output $__fist_line
        $__fist_parent = Split-Path -Parent -Path $__fist_line
        if (-not [string]::IsNullOrEmpty($__fist_parent) -and (Test-Path -LiteralPath $__fist_parent -PathType Container)) {
            Set-Location -LiteralPath $__fist_parent
        }
    }
}

function $${NAV_NAME} {
    $__fist_prev_verbosity = $env:FS_VERBOSITY
    $__fist_prev_initial = $env:FS_INITIAL_INPUT
    try {
        $env:FS_VERBOSITY = '1'
        $${Z_NAME} @args './'
        if ($LASTEXITCODE -eq 22) {
            $env:FS_INITIAL_INPUT = ($args -join ' ')
            $${Z_NAME}
        }
    } finally {
        $env:FS_VERBOSITY = $__fist_prev_verbosity
        $env:FS_INITIAL_INPUT = $__fist_prev_initial
    }
}

function $${OPEN_NAME} {
    $__fist_args = @($args)
    $__fist_q = ($__fist_args -join ' ')
    # a trailing `.` word switches to the dirs table
    if ($__fist_q -eq '.' -or $__fist_q.EndsWith(' .')) {
        $__fist_rest = if ($__fist_args.Count -gt 1) { @($__fist_args[0..($__fist_args.Count - 2)]) } else { @() }
        & '$${BINARY_PATH}' ':dir' $${OPEN_ARGS} --cd '--opener=$${OPEN_CMD}' -- @__fist_rest
    } else {
        & '$${BINARY_PATH}' ':file' $${OPEN_ARGS} --cd '--opener=$${OPEN_CMD}' "--query=$__fist_q"
    }
}

if (-not $global:__fist_hook_installed) {
    $global:__fist_hook_installed = $true
    $global:__fist_last_pwd = if ($PWD.Provider.Name -eq 'FileSystem') { $PWD.ProviderPath } else { $null }
    $global:__fist_prev_prompt = if (Test-Path Function:\prompt) { ${function:prompt} } else { $null }

    function global:prompt {
        if ($PWD.Provider.Name -eq 'FileSystem') {
            $__fist_cwd = $PWD.ProviderPath
            if ($__fist_cwd -ne $global:__fist_last_pwd) {
                $global:__fist_last_pwd = $__fist_cwd
                & '$${BINARY_PATH}' ':tool' bump $__fist_cwd
            }
        }
        if ($global:__fist_prev_prompt) {
            & $global:__fist_prev_prompt
        } else {
            "PS $($executionContext.SessionState.Path.CurrentLocation)$('>' * ($nestedPromptLevel + 1)) "
        }
    }
}

# Run fist with stdout captured as UTF-8 while keeping stdin/stderr attached to
# the console (PowerShell's `&` inside PSReadLine key handlers redirects stderr,
# forcing fallback to unbuffered CONOUT$).
function __fist_run_capture {
    param([string]$Arguments)
    $__fist_psi = New-Object System.Diagnostics.ProcessStartInfo
    $__fist_psi.FileName = '$${BINARY_PATH}'
    $__fist_psi.Arguments = $Arguments
    $__fist_psi.UseShellExecute = $false
    $__fist_psi.RedirectStandardOutput = $true
    $__fist_psi.RedirectStandardInput = $false
    $__fist_psi.RedirectStandardError = $false
    $__fist_psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    if ($PWD.Provider.Name -eq 'FileSystem') {
        $__fist_psi.WorkingDirectory = $PWD.ProviderPath
    }
    $__fist_proc = [System.Diagnostics.Process]::Start($__fist_psi)
    try {
        $__fist_out = $__fist_proc.StandardOutput.ReadToEnd()
        $__fist_proc.WaitForExit()
        $global:LASTEXITCODE = $__fist_proc.ExitCode
        return $__fist_out
    } finally {
        $__fist_proc.Dispose()
    }
}

function __fist_dir_widget {
    $__fist_out = __fist_run_capture ':: $${DIRW_ARGS} --cd -- .'
    $__fist_line = if ($__fist_out) { ($__fist_out -split "`r?`n", 2)[0] } else { '' }
    if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrEmpty($__fist_line)) {
        [Microsoft.PowerShell.PSConsoleReadLine]::InvokePrompt()
        return
    }

    if (Test-Path -LiteralPath $__fist_line -PathType Container) {
        Set-Location -LiteralPath $__fist_line
    } elseif (Test-Path -LiteralPath $__fist_line -PathType Leaf) {
        $__fist_dir = Split-Path -Parent -Path $__fist_line
        if (-not [string]::IsNullOrEmpty($__fist_dir) -and (Test-Path -LiteralPath $__fist_dir -PathType Container)) {
            Set-Location -LiteralPath $__fist_dir
        }
        $__fist_base = (Split-Path -Leaf -Path $__fist_line) -replace "'", "''"
        [Microsoft.PowerShell.PSConsoleReadLine]::Insert(" '$__fist_base' ")
    }
    [Microsoft.PowerShell.PSConsoleReadLine]::InvokePrompt()
}

function __fist_file_widget {
    $__fist_results = __fist_run_capture '"--opener=$${FILEW_CMD}" --output-sep=\0 :: $${FILEW_ARGS}'
    if ($LASTEXITCODE -eq 0 -and -not [string]::IsNullOrEmpty($__fist_results)) {
        foreach ($__fist_item in ($__fist_results -split "`0")) {
            $__fist_item = $__fist_item.TrimEnd("`r", "`n")
            if (-not [string]::IsNullOrEmpty($__fist_item)) {
                $__fist_escaped = $__fist_item -replace "'", "''"
                [Microsoft.PowerShell.PSConsoleReadLine]::Insert(" '$__fist_escaped' ")
            }
        }
    }
    [Microsoft.PowerShell.PSConsoleReadLine]::InvokePrompt()
}

function __fist_rg_widget {
    $__fist_results = __fist_run_capture '"--opener=$${RGW_CMD}" --output-sep=\0 :rg $${RGW_ARGS}'
    if ($LASTEXITCODE -eq 0 -and -not [string]::IsNullOrEmpty($__fist_results)) {
        foreach ($__fist_item in ($__fist_results -split "`0")) {
            $__fist_item = $__fist_item.TrimEnd("`r", "`n")
            if (-not [string]::IsNullOrEmpty($__fist_item)) {
                $__fist_escaped = $__fist_item -replace "'", "''"
                [Microsoft.PowerShell.PSConsoleReadLine]::Insert(" '$__fist_escaped' ")
            }
        }
    }
    [Microsoft.PowerShell.PSConsoleReadLine]::InvokePrompt()
}

if (Get-Command Set-PSReadLineKeyHandler -ErrorAction SilentlyContinue) {
    if (-not [string]::IsNullOrEmpty('$${DIRW_BIND}')) {
        Set-PSReadLineKeyHandler -Chord '$${DIRW_BIND}' -BriefDescription 'fist dir widget' -ScriptBlock { __fist_dir_widget }
    }
    if (-not [string]::IsNullOrEmpty('$${FILEW_BIND}')) {
        Set-PSReadLineKeyHandler -Chord '$${FILEW_BIND}' -BriefDescription 'fist file widget' -ScriptBlock { __fist_file_widget }
    }
    if (-not [string]::IsNullOrEmpty('$${RGW_BIND}')) {
        Set-PSReadLineKeyHandler -Chord '$${RGW_BIND}' -BriefDescription 'fist rg widget' -ScriptBlock { __fist_rg_widget }
    }
}
