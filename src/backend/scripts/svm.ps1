# Super-V Manager function library.
#
# Loaded once into each PowerShell session. Every public function is named
# Svm-<Name>, takes a single argument object ($a, parsed from JSON) and
# returns at most one plain data object (hashtable / string / number).
# Arguments are always data: nothing from $a is ever evaluated as code.

Set-StrictMode -Off
$global:ErrorActionPreference = 'Stop'
$global:SvmGuestSessions = @{}
$global:SvmSessionToken = [guid]::NewGuid().ToString()

# ---------------------------------------------------------------------------
# Helpers

function SvmUnix($date) {
    if ($null -eq $date) { return [int64]0 }
    try { return [int64]([DateTimeOffset]$date.ToUniversalTime()).ToUnixTimeSeconds() } catch { return [int64]0 }
}

function SvmGuid($value) {
    return ([guid]"$value").ToString()
}

function SvmVm($a) {
    return Get-VM -Id (SvmGuid $a.id)
}

function SvmProgress($activity, $status, $percent) {
    Write-Progress -Activity $activity -Status $status -PercentComplete ([int]$percent)
}

function SvmSafeFileName($name) {
    $safe = ("$name" -replace '[<>:"/\\|?*\x00-\x1f]', '_').Trim().TrimEnd('.', ' ')
    if (-not $safe) { $safe = 'VM' }
    return $safe
}

function SvmSnapshot($vm, $checkpointId) {
    $wanted = SvmGuid $checkpointId
    $snap = @(Get-VMSnapshot -VM $vm) | Where-Object { $_.Id.ToString() -eq $wanted } | Select-Object -First 1
    if (-not $snap) { throw 'The checkpoint no longer exists.' }
    return $snap
}

function SvmNic($vm, $nicId) {
    $nic = @(Get-VMNetworkAdapter -VM $vm) | Where-Object { "$($_.Id)" -eq "$nicId" } | Select-Object -First 1
    if (-not $nic) { throw 'The network adapter no longer exists.' }
    return $nic
}

function SvmHardDisk($vm, $slot) {
    $drive = @(Get-VMHardDiskDrive -VM $vm) | Where-Object {
        "$($_.ControllerType)" -eq "$($slot.controller_type)" -and
        [int]$_.ControllerNumber -eq [int]$slot.controller_number -and
        [int]$_.ControllerLocation -eq [int]$slot.controller_location
    } | Select-Object -First 1
    if (-not $drive) { throw 'The hard drive no longer exists.' }
    return $drive
}

function SvmDvd($vm, $slot) {
    $drive = @(Get-VMDvdDrive -VM $vm) | Where-Object {
        "$($_.ControllerType)" -eq "$($slot.controller_type)" -and
        [int]$_.ControllerNumber -eq [int]$slot.controller_number -and
        [int]$_.ControllerLocation -eq [int]$slot.controller_location
    } | Select-Object -First 1
    if (-not $drive) { throw 'The DVD drive no longer exists.' }
    return $drive
}

function SvmVhdInfo($vhd) {
    return [ordered]@{
        path          = "$($vhd.Path)"
        format        = "$($vhd.VhdFormat)"
        kind          = "$($vhd.VhdType)"
        size          = [uint64]$vhd.Size
        file_size     = [uint64]$vhd.FileSize
        minimum_size  = [uint64]$vhd.MinimumSize
        parent_path   = "$($vhd.ParentPath)"
        attached      = [bool]$vhd.Attached
        fragmentation = [int]$vhd.FragmentationPercentage
    }
}

# What every virtual machine says about enhanced sessions, by id:
# 2 = available, 3 = not allowed on this host, 6 = not available right now.
function SvmEnhancedStates {
    $states = @{}
    try {
        $systems = Get-CimInstance -Namespace 'root\virtualization\v2' -Query 'SELECT Name, EnhancedSessionModeState FROM Msvm_ComputerSystem' -ErrorAction Stop
        foreach ($system in @($systems)) {
            if ($system.Name -and $null -ne $system.EnhancedSessionModeState) {
                $states["$($system.Name)".ToLowerInvariant()] = [int]$system.EnhancedSessionModeState
            }
        }
    } catch { }
    return $states
}

function SvmVmSummary($vm, $enhanced = @{}) {
    $enhancedState = 0
    $key = $vm.Id.ToString().ToLowerInvariant()
    if ($enhanced.ContainsKey($key)) { $enhancedState = [int]$enhanced[$key] }
    $ips = @()
    try {
        $ips = @(foreach ($nic in @($vm.NetworkAdapters)) { foreach ($ip in @($nic.IPAddresses)) { if ($ip) { "$ip" } } })
    } catch { $ips = @() }
    return [ordered]@{
        id              = $vm.Id.ToString()
        name            = "$($vm.Name)"
        state           = "$($vm.State)"
        status          = "$($vm.Status)"
        cpu_usage       = [int]$vm.CPUUsage
        memory_assigned = [uint64]$vm.MemoryAssigned
        memory_demand   = [uint64]$vm.MemoryDemand
        memory_startup  = [uint64]$vm.MemoryStartup
        dynamic_memory  = [bool]$vm.DynamicMemoryEnabled
        uptime_secs     = [uint64][math]::Max(0, [math]::Floor($vm.Uptime.TotalSeconds))
        generation      = [int]$vm.Generation
        version         = "$($vm.Version)"
        processor_count = [int]$vm.ProcessorCount
        notes           = "$($vm.Notes)"
        heartbeat       = "$($vm.Heartbeat)"
        ip_addresses    = [string[]]$ips
        created         = (SvmUnix $vm.CreationTime)
        has_checkpoints = ($null -ne $vm.ParentSnapshotId)
        enhanced_session = $enhancedState
    }
}

function SvmBootDescription($entry) {
    $device = $entry.Device
    switch ("$($entry.BootType)") {
        'Drive' {
            $what = 'Hard drive'
            if ($device -and $device.GetType().Name -eq 'DvdDrive') { $what = 'DVD drive' }
            $slot = "$($device.ControllerType) $($device.ControllerNumber):$($device.ControllerLocation)"
            if ($device.Path) { return "$what - $(Split-Path -Leaf "$($device.Path)") ($slot)" }
            return "$what ($slot)"
        }
        'Network' { return "Network adapter - $($device.Name)" }
        default {
            if ($entry.Description) { return "$($entry.Description)" }
            return "$($entry.FirmwarePath)"
        }
    }
}

# A virtual switch can belong to a folder: only virtual machines in that
# folder, or in a folder below it, may use it. The folder is kept in the
# switch's notes, on a line of its own: [Super-V folder: Lab/Web]
function SvmSwitchFolder($switch) {
    foreach ($line in ("$($switch.Notes)" -split "`r?`n")) {
        if ($line.Trim() -match '^\[Super-V folder: (.*)\]$') { return $Matches[1].Trim().Trim('/') }
    }
    return ''
}

function SvmFolderOf([string]$name) {
    $i = $name.LastIndexOf('/')
    if ($i -lt 0) { return '' }
    return $name.Substring(0, $i)
}

function SvmWithin([string]$folder, [string]$ancestor) {
    if (-not $ancestor) { return $true }
    return [string]::Equals($folder, $ancestor, 'Ordinal') -or $folder.StartsWith("$ancestor/", [StringComparison]::Ordinal)
}

# Refuses to connect a virtual machine to a switch of a folder it is not in.
function SvmRequireSwitchInScope([string]$switchName, [string]$vmName) {
    if (-not $switchName) { return }
    $switch = @(Get-VMSwitch -Name $switchName -ErrorAction SilentlyContinue) | Select-Object -First 1
    if (-not $switch) { return }
    $scope = SvmSwitchFolder $switch
    if ($scope -and -not (SvmWithin (SvmFolderOf $vmName) $scope)) {
        throw "The switch '$switchName' belongs to the folder '$scope' and can only be used by virtual machines inside it."
    }
}

# Disconnects the adapters of a virtual machine from switches of folders it
# is no longer in. Returns the names of those switches.
function SvmEnforceSwitchScope($vm) {
    $folder = SvmFolderOf "$($vm.Name)"
    $cut = @()
    foreach ($nic in @(Get-VMNetworkAdapter -VM $vm)) {
        if (-not $nic.SwitchName) { continue }
        $switch = $null
        try { $switch = Get-VMSwitch -Id $nic.SwitchId -ErrorAction Stop } catch { }
        if (-not $switch) { continue }
        $scope = SvmSwitchFolder $switch
        if ($scope -and -not (SvmWithin $folder $scope)) {
            Disconnect-VMNetworkAdapter -VMNetworkAdapter $nic
            $cut += "$($switch.Name)"
        }
    }
    return ,[string[]]$cut
}

# The notes of a switch with its folder line replaced (or removed, for '').
function SvmNotesWithFolder([string]$notes, [string]$folder) {
    $kept = @(($notes -split "`r?`n") | Where-Object { $_.Trim() -notmatch '^\[Super-V folder: .*\]$' })
    $text = ($kept -join "`r`n").TrimEnd()
    if ($folder) {
        if ($text) { $text = "$text`r`n" }
        $text = "$text[Super-V folder: $folder]"
    }
    return $text
}

# Presses Enter in a virtual machine for a few seconds, which answers the
# "Press any key to boot from CD or DVD" of a Windows installation disc.
function SvmPressEnter($vm, [int]$seconds) {
    try {
        $ns = 'root\virtualization\v2'
        $system = Get-CimInstance -Namespace $ns -ClassName Msvm_ComputerSystem -Filter "Name='$($vm.Id.ToString().ToUpper())'"
        $keyboard = Get-CimAssociatedInstance -InputObject $system -ResultClassName Msvm_Keyboard | Select-Object -First 1
        if (-not $keyboard) { return }
        $until = (Get-Date).AddSeconds($seconds)
        while ((Get-Date) -lt $until) {
            try { Invoke-CimMethod -InputObject $keyboard -MethodName TypeKey -Arguments @{ keyCode = [uint32]13 } | Out-Null } catch { }
            Start-Sleep -Milliseconds 350
        }
    } catch { }
}

function SvmIsSetupDisc([string]$path) {
    return [bool]($path -and ((Split-Path -Leaf $path) -like 'SuperV-Setup*.iso'))
}

function SvmRequireOff($vm, $what) {
    if ("$($vm.State)" -ne 'Off') {
        throw "$what requires the virtual machine to be turned off (it is currently $("$($vm.State)".ToLower()))."
    }
}

# ---------------------------------------------------------------------------
# Host

function Svm-HostInfo {
    param($a)
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    $hvAdmins = New-Object Security.Principal.SecurityIdentifier('S-1-5-32-578')
    $os = Get-CimInstance -ClassName Win32_OperatingSystem
    $cs = Get-CimInstance -ClassName Win32_ComputerSystem
    $info = [ordered]@{
        computer_name         = "$($env:COMPUTERNAME)"
        os_caption            = "$($os.Caption)".Trim()
        os_build              = "$($os.BuildNumber)"
        is_admin              = [bool]$principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
        is_hyperv_admin       = [bool]$principal.IsInRole($hvAdmins)
        module_available      = [bool](Get-Module -ListAvailable -Name Hyper-V)
        accessible            = $false
        error                 = ''
        logical_processors    = [int]$cs.NumberOfLogicalProcessors
        memory_capacity       = [uint64]$cs.TotalPhysicalMemory
        memory_available      = [uint64]([uint64]$os.FreePhysicalMemory * 1024)
        default_vm_path       = ''
        default_vhd_path      = ''
        enhanced_session_mode = $false
        numa_spanning         = $false
        culture               = ''
        time_zone             = ''
    }
    try { $info.culture = "$((Get-Culture).Name)" } catch { }
    try { $info.time_zone = "$([TimeZoneInfo]::Local.Id)" } catch { }
    if ($info.module_available) {
        try {
            $h = Get-VMHost
            $info.accessible = $true
            $info.default_vm_path = "$($h.VirtualMachinePath)"
            $info.default_vhd_path = "$($h.VirtualHardDiskPath)"
            $info.enhanced_session_mode = [bool]$h.EnableEnhancedSessionMode
            $info.numa_spanning = [bool]$h.NumaSpanningEnabled
            if ($h.LogicalProcessorCount) { $info.logical_processors = [int]$h.LogicalProcessorCount }
        } catch {
            $info.error = "$($_.Exception.Message)".Trim()
        }
    } else {
        $info.error = 'The Hyper-V PowerShell module is not installed. Turn on the Hyper-V Windows feature (including the management tools) and restart.'
    }
    return $info
}

function Svm-SetHostSettings {
    param($a)
    Set-VMHost -VirtualMachinePath "$($a.default_vm_path)" -VirtualHardDiskPath "$($a.default_vhd_path)" -EnableEnhancedSessionMode ([bool]$a.enhanced_session_mode)
    return $null
}

function Svm-RestartElevated {
    param($a)
    $exe = "$($a.exe)"
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Cannot locate the application executable.' }
    Start-Process -FilePath $exe -Verb RunAs
    return $null
}

function Svm-OpenPath {
    param($a)
    $path = "$($a.path)"
    $explorer = Join-Path $env:SystemRoot 'explorer.exe'
    if (Test-Path -LiteralPath $path -PathType Container) {
        Start-Process -FilePath $explorer -ArgumentList "`"$path`""
    } elseif (Test-Path -LiteralPath $path) {
        Start-Process -FilePath $explorer -ArgumentList "/select,`"$path`""
    } else {
        throw "The path '$path' does not exist."
    }
    return $null
}

# ---------------------------------------------------------------------------
# Virtual machines: queries

function Svm-ListVms {
    param($a)
    $enhanced = SvmEnhancedStates
    $vms = @(foreach ($vm in @(Get-VM)) { SvmVmSummary $vm $enhanced })
    return @{ vms = $vms }
}

function Svm-VmDetails {
    param($a)
    $vm = SvmVm $a
    $generation = [int]$vm.Generation
    $proc = Get-VMProcessor -VM $vm
    $mem = Get-VMMemory -VM $vm

    $firmware = [ordered]@{ secure_boot = $false; secure_boot_template = ''; boot_order = @() }
    if ($generation -eq 2) {
        $fw = Get-VMFirmware -VM $vm
        $firmware.secure_boot = ("$($fw.SecureBoot)" -eq 'On')
        $firmware.secure_boot_template = "$($fw.SecureBootTemplate)"
        $firmware.boot_order = @(foreach ($entry in @($fw.BootOrder)) {
            [ordered]@{ kind = "$($entry.BootType)"; description = (SvmBootDescription $entry) }
        })
    } else {
        $bios = Get-VMBios -VM $vm
        $labels = @{ CD = 'CD/DVD drive'; IDE = 'IDE hard drive'; LegacyNetworkAdapter = 'Legacy network adapter (PXE)'; Floppy = 'Floppy' }
        $firmware.boot_order = @(foreach ($entry in @($bios.StartupOrder)) {
            $label = $labels["$entry"]
            if (-not $label) { $label = "$entry" }
            [ordered]@{ kind = "$entry"; description = $label }
        })
    }

    $security = [ordered]@{ tpm_enabled = $false; shielded = $false; encrypt_state = $false }
    try {
        $sec = Get-VMSecurity -VM $vm
        $security.tpm_enabled = [bool]$sec.TpmEnabled
        $security.shielded = [bool]$sec.Shielded
        $security.encrypt_state = [bool]$sec.EncryptStateAndVmMigrationTraffic
    } catch { }

    $disks = @(foreach ($drive in @(Get-VMHardDiskDrive -VM $vm)) {
        $d = [ordered]@{
            controller_type     = "$($drive.ControllerType)"
            controller_number   = [int]$drive.ControllerNumber
            controller_location = [int]$drive.ControllerLocation
            path                = "$($drive.Path)"
            disk_number         = $null
            vhd                 = $null
        }
        if ($null -ne $drive.DiskNumber) {
            $d.disk_number = [int]$drive.DiskNumber
        } elseif ($drive.Path) {
            try { $d.vhd = SvmVhdInfo (Get-VHD -Path "$($drive.Path)") } catch { }
        }
        $d
    })

    $dvds = @(foreach ($drive in @(Get-VMDvdDrive -VM $vm)) {
        [ordered]@{
            controller_type     = "$($drive.ControllerType)"
            controller_number   = [int]$drive.ControllerNumber
            controller_location = [int]$drive.ControllerLocation
            path                = "$($drive.Path)"
        }
    })

    $nics = @(foreach ($nic in @(Get-VMNetworkAdapter -VM $vm)) {
        $vlan = $null
        try {
            $setting = $nic.VlanSetting
            if ($setting -and "$($setting.OperationMode)" -eq 'Access') { $vlan = [int]$setting.AccessVlanId }
        } catch { }
        [ordered]@{
            id           = "$($nic.Id)"
            name         = "$($nic.Name)"
            switch_name  = "$($nic.SwitchName)"
            mac_address  = "$($nic.MacAddress)"
            dynamic_mac  = [bool]$nic.DynamicMacAddressEnabled
            mac_spoofing = ("$($nic.MacAddressSpoofing)" -eq 'On')
            vlan_id      = $vlan
            ip_addresses = [string[]]@(foreach ($ip in @($nic.IPAddresses)) { if ($ip) { "$ip" } })
            status       = (@($nic.Status) -join ', ')
            legacy       = [bool]$nic.IsLegacy
        }
    })

    $services = @(foreach ($svc in @(Get-VMIntegrationService -VM $vm)) {
        [ordered]@{
            id      = "$($svc.Id)"
            name    = "$($svc.Name)"
            enabled = [bool]$svc.Enabled
            status  = "$($svc.PrimaryStatusDescription)"
        }
    })

    $checkpoints = @(foreach ($snap in @(Get-VMSnapshot -VM $vm)) {
        [ordered]@{
            id        = "$($snap.Id)"
            name      = "$($snap.Name)"
            parent_id = "$($snap.ParentSnapshotId)"
            created   = (SvmUnix $snap.CreationTime)
            kind      = "$($snap.SnapshotType)"
        }
    })

    $gpu = [ordered]@{
        adapters                     = @()
        guest_controlled_cache_types = [bool]$vm.GuestControlledCacheTypes
        low_mmio                     = [uint64]$vm.LowMemoryMappedIoSpace
        high_mmio                    = [uint64]$vm.HighMemoryMappedIoSpace
    }
    if (Get-Command -Name Get-VMGpuPartitionAdapter -ErrorAction SilentlyContinue) {
        try {
            $gpu.adapters = @(foreach ($adapter in @(Get-VMGpuPartitionAdapter -VM $vm)) {
                [ordered]@{ instance_path = "$($adapter.InstancePath)"; max_vram = [uint64]$adapter.MaxPartitionVRAM }
            })
        } catch { }
    }

    $scsi = 0
    try { $scsi = @(Get-VMScsiController -VM $vm).Count } catch { }

    return [ordered]@{
        id                    = $vm.Id.ToString()
        generation            = $generation
        path                  = "$($vm.Path)"
        config_location       = "$($vm.ConfigurationLocation)"
        snapshot_location     = "$($vm.SnapshotFileLocation)"
        smart_paging_path     = "$($vm.SmartPagingFilePath)"
        general               = [ordered]@{
            notes                  = "$($vm.Notes)"
            automatic_start_action = "$($vm.AutomaticStartAction)"
            automatic_start_delay  = [int]$vm.AutomaticStartDelay
            automatic_stop_action  = "$($vm.AutomaticStopAction)"
            checkpoint_type        = "$($vm.CheckpointType)"
            automatic_checkpoints  = [bool]$vm.AutomaticCheckpointsEnabled
        }
        processor             = [ordered]@{
            count                       = [int]$proc.Count
            nested_virtualization       = [bool]$proc.ExposeVirtualizationExtensions
            reserve                     = [int]$proc.Reserve
            maximum                     = [int]$proc.Maximum
            relative_weight             = [int]$proc.RelativeWeight
            compatibility_for_migration = [bool]$proc.CompatibilityForMigrationEnabled
        }
        memory                = [ordered]@{
            startup  = [uint64]$mem.Startup
            dynamic  = [bool]$mem.DynamicMemoryEnabled
            minimum  = [uint64]$mem.Minimum
            maximum  = [uint64]$mem.Maximum
            buffer   = [int]$mem.Buffer
            priority = [int]$mem.Priority
        }
        firmware              = $firmware
        security              = $security
        scsi_controllers      = [int]$scsi
        disks                 = $disks
        dvds                  = $dvds
        nics                  = $nics
        integration_services  = $services
        checkpoints           = $checkpoints
        current_checkpoint_id = "$($vm.ParentSnapshotId)"
        gpu                   = $gpu
    }
}

function SvmThumbnailResult($returnValue, $imageData, [int]$width, [int]$height) {
    if ([int64]$returnValue -ne 0) { throw "Hyper-V answered with code $returnValue." }
    $bytes = [byte[]]$imageData
    if (-not $bytes -or $bytes.Length -eq 0) { throw 'Hyper-V returned an empty picture.' }
    if ($bytes.Length -ne $width * $height * 2) {
        throw "Hyper-V returned $($bytes.Length) bytes for a picture of $width x $height."
    }
    # ImageData is RGB565, little endian, top-down.
    return @{ width = $width; height = $height; data = [Convert]::ToBase64String($bytes); error = '' }
}

function Svm-Thumbnail {
    param($a)
    $id = (SvmGuid $a.id).ToUpper()
    $width = [int]$a.width
    $height = [int]$a.height
    $ns = 'root\virtualization\v2'
    $reasons = @()

    # First the way Hyper-V Manager itself asks: classic WMI, with the
    # settings object passed by its path.
    try {
        $system = Get-WmiObject -Namespace $ns -Class Msvm_ComputerSystem -Filter "Name='$id'"
        if (-not $system) { throw 'The virtual machine was not found.' }
        $settings = @($system.GetRelated('Msvm_VirtualSystemSettingData', 'Msvm_SettingsDefineState', $null, $null, 'SettingData', 'ManagedElement', $false, $null)) | Select-Object -First 1
        if (-not $settings) { throw 'The virtual machine has no active settings.' }
        $service = Get-WmiObject -Namespace $ns -Class Msvm_VirtualSystemManagementService
        $result = $service.GetVirtualSystemThumbnailImage($settings.__PATH, [uint16]$width, [uint16]$height)
        return (SvmThumbnailResult $result.ReturnValue $result.ImageData $width $height)
    } catch {
        $reasons += "$($_.Exception.Message)".Trim()
    }

    # Then the newer CIM interface.
    try {
        $system = Get-CimInstance -Namespace $ns -ClassName Msvm_ComputerSystem -Filter "Name='$id'"
        if (-not $system) { throw 'The virtual machine was not found.' }
        $settings = Get-CimAssociatedInstance -InputObject $system -ResultClassName Msvm_VirtualSystemSettingData -Association Msvm_SettingsDefineState | Select-Object -First 1
        if (-not $settings) { throw 'The virtual machine has no active settings.' }
        $service = Get-CimInstance -Namespace $ns -ClassName Msvm_VirtualSystemManagementService
        $arguments = @{ TargetSystem = $settings; WidthPixels = [uint16]$width; HeightPixels = [uint16]$height }
        $result = Invoke-CimMethod -InputObject $service -MethodName GetVirtualSystemThumbnailImage -Arguments $arguments
        return (SvmThumbnailResult $result.ReturnValue $result.ImageData $width $height)
    } catch {
        $reasons += "$($_.Exception.Message)".Trim()
    }

    $reasons = @($reasons | Select-Object -Unique)
    return @{ width = 0; height = 0; data = ''; error = ($reasons -join ' / ') }
}

# ---------------------------------------------------------------------------
# Virtual machines: power

function Svm-Start { param($a) Start-VM -VM (SvmVm $a); return $null }
function Svm-TurnOff { param($a) Stop-VM -VM (SvmVm $a) -TurnOff -Force; return $null }
function Svm-ShutDown { param($a) Stop-VM -VM (SvmVm $a) -Force; return $null }
function Svm-Save { param($a) Save-VM -VM (SvmVm $a); return $null }
function Svm-Pause { param($a) Suspend-VM -VM (SvmVm $a); return $null }
function Svm-Resume { param($a) Resume-VM -VM (SvmVm $a); return $null }
function Svm-Reset { param($a) Restart-VM -VM (SvmVm $a) -Force; return $null }
function Svm-DeleteSavedState { param($a) Remove-VMSavedState -VM (SvmVm $a); return $null }

function Svm-Connect {
    param($a)
    $vm = SvmVm $a
    $vmconnect = Join-Path $env:SystemRoot 'System32\vmconnect.exe'
    if (-not (Test-Path -LiteralPath $vmconnect)) { throw 'vmconnect.exe was not found. Install the Hyper-V GUI management tools.' }
    Start-Process -FilePath $vmconnect -ArgumentList @('localhost', '-G', $vm.Id.ToString())
    return $null
}

# ---------------------------------------------------------------------------
# Virtual machines: lifecycle

function Svm-CreateVm {
    param($a)
    $segments = @("$($a.name)" -split '/' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    if ($segments.Count -eq 0) { throw 'A virtual machine name is required.' }
    $fullName = $segments -join '/'
    $leaf = SvmSafeFileName $segments[$segments.Count - 1]

    # Files mirror the folder structure: <base>\Folder\Sub\Name\...
    $dir = "$($a.base_path)"
    if (-not $dir) { $dir = "$((Get-VMHost).VirtualMachinePath)" }
    for ($i = 0; $i -lt $segments.Count - 1; $i++) { $dir = Join-Path $dir (SvmSafeFileName $segments[$i]) }
    $vmDir = Join-Path $dir $leaf

    $generation = [int]$a.generation
    $created = $null
    $newVhd = $null
    $setupDisc = $null
    SvmRequireSwitchInScope "$($a.switch_name)" $fullName
    try {
        SvmProgress 'Creating virtual machine' 'Creating configuration' 10
        if ($a.switch_name) {
            $created = New-VM -Name $leaf -Generation $generation -MemoryStartupBytes ([int64]$a.memory_startup) -Path $dir -NoVHD -SwitchName "$($a.switch_name)"
        } else {
            $created = New-VM -Name $leaf -Generation $generation -MemoryStartupBytes ([int64]$a.memory_startup) -Path $dir -NoVHD
        }
        $vm = $created
        Set-VM -VM $vm -ProcessorCount ([int]$a.processor_count) -AutomaticCheckpointsEnabled ([bool]$a.automatic_checkpoints)
        Set-VMMemory -VM $vm -DynamicMemoryEnabled ([bool]$a.dynamic_memory)

        SvmProgress 'Creating virtual machine' 'Configuring storage' 35
        if ($a.disk.Create) {
            $vhdDir = Join-Path $vmDir 'Virtual Hard Disks'
            $vhdPath = Join-Path $vhdDir "$leaf.vhdx"
            if (Test-Path -LiteralPath $vhdPath) { throw "A virtual hard disk already exists at $vhdPath." }
            New-Item -ItemType Directory -Force -Path $vhdDir | Out-Null
            New-VHD -Path $vhdPath -SizeBytes ([uint64]$a.disk.Create.size) -Dynamic | Out-Null
            $newVhd = $vhdPath
            Add-VMHardDiskDrive -VM $vm -Path $vhdPath
        } elseif ($a.disk.Existing) {
            Add-VMHardDiskDrive -VM $vm -Path "$($a.disk.Existing.path)"
        }

        if ($a.iso_path) {
            $dvd = @(Get-VMDvdDrive -VM $vm) | Select-Object -First 1
            if ($dvd) {
                Set-VMDvdDrive -VMDvdDrive $dvd -Path "$($a.iso_path)"
            } else {
                Add-VMDvdDrive -VM $vm -Path "$($a.iso_path)"
            }
        }
        if ($a.setup_disc) {
            # The answers for an unattended installation, on a second disc.
            # It is written to a temporary file by the application and gets
            # its place next to the virtual machine here.
            $kind = "$($a.setup_kind)" -replace '[^A-Za-z]', ''
            New-Item -ItemType Directory -Force -Path $vmDir | Out-Null
            $discPath = Join-Path $vmDir "SuperV-Setup-$kind.iso"
            Move-Item -LiteralPath "$($a.setup_disc)" -Destination $discPath -Force
            $setupDisc = $discPath
            Add-VMDvdDrive -VM $vm -Path $discPath
        }

        SvmProgress 'Creating virtual machine' 'Configuring firmware' 60
        if ($generation -eq 2) {
            if ($a.secure_boot) {
                $template = "$($a.secure_boot_template)"
                if (-not $template) { $template = 'MicrosoftWindows' }
                Set-VMFirmware -VM $vm -EnableSecureBoot On -SecureBootTemplate $template
            } else {
                Set-VMFirmware -VM $vm -EnableSecureBoot Off
            }
            # Boot from the installation media first, then the disk, then PXE.
            $order = @()
            $firstDvd = @(Get-VMDvdDrive -VM $vm) | Select-Object -First 1
            $firstDisk = @(Get-VMHardDiskDrive -VM $vm) | Select-Object -First 1
            $firstNic = @(Get-VMNetworkAdapter -VM $vm) | Select-Object -First 1
            foreach ($device in @($firstDvd, $firstDisk, $firstNic)) { if ($device) { $order += $device } }
            if ($order.Count -gt 0) { Set-VMFirmware -VM $vm -BootOrder $order }
            if ($a.tpm) {
                Set-VMKeyProtector -VM $vm -NewLocalKeyProtector
                Enable-VMTPM -VM $vm
            }
        }
        if ($a.nested_virtualization) { Set-VMProcessor -VM $vm -ExposeVirtualizationExtensions $true }

        SvmProgress 'Creating virtual machine' 'Finishing' 85
        if ($fullName -cne $leaf) { Rename-VM -VM $vm -NewName $fullName }
        if ($a.start_after_creation) {
            Start-VM -VM $vm
            if ($a.press_key) {
                # Only now, while the disk is still empty: later, the same
                # key would start the installation all over again.
                SvmProgress 'Creating virtual machine' 'Starting the installer' 92
                SvmPressEnter $vm 10
            }
        }
        return @{ id = $vm.Id.ToString() }
    } catch {
        $failure = $_
        if ($created) { try { Remove-VM -VM $created -Force } catch { } }
        if ($newVhd) { try { Remove-Item -LiteralPath $newVhd -Force } catch { } }
        if ($setupDisc) { try { Remove-Item -LiteralPath $setupDisc -Force } catch { } }
        throw $failure
    }
}

# Takes the setup disc of an unattended installation out of a virtual
# machine and deletes it: it holds the password of the first account.
function Svm-RemoveSetupDisc {
    param($a)
    $vm = SvmVm $a
    $removed = 0
    foreach ($dvd in @(Get-VMDvdDrive -VM $vm)) {
        $path = "$($dvd.Path)"
        if (-not (SvmIsSetupDisc $path)) { continue }
        try {
            Remove-VMDvdDrive -VMDvdDrive $dvd
        } catch {
            # A drive on an IDE controller cannot be removed while the
            # machine runs; emptying it is enough to free the file.
            Set-VMDvdDrive -VMDvdDrive $dvd -Path $null
        }
        Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
        $removed++
    }
    if ($removed -eq 0) { throw 'This virtual machine has no setup disc.' }
    return @{ removed = $removed }
}

function Svm-RenameVm {
    param($a)
    $newName = "$($a.new_name)".Trim()
    if (-not $newName) { throw 'A name is required.' }
    $vm = SvmVm $a
    Rename-VM -VM $vm -NewName $newName
    $cut = SvmEnforceSwitchScope (Get-VM -Id $vm.Id)
    return @{ disconnected = [string[]]$cut }
}

function Svm-RenameMany {
    param($a)
    # A folder that is renamed or moved takes its switches along.
    if ($a.folder_move) {
        $from = "$($a.folder_move[0])"
        $to = "$($a.folder_move[1])"
        if ($from) {
            foreach ($switch in @(Get-VMSwitch)) {
                $scope = SvmSwitchFolder $switch
                if (-not $scope -or -not (SvmWithin $scope $from)) { continue }
                $rest = $scope.Substring($from.Length).TrimStart('/')
                $moved = (@($to, $rest) | Where-Object { $_ }) -join '/'
                Set-VMSwitch -VMSwitch $switch -Notes (SvmNotesWithFolder "$($switch.Notes)" $moved)
            }
        }
    }
    $items = @($a.renames)
    $done = 0
    $cut = @()
    foreach ($item in $items) {
        # Each item is a [id, new_name] pair.
        $vm = Get-VM -Id (SvmGuid $item[0])
        SvmProgress 'Moving virtual machines' "$($vm.Name)" (100 * $done / [math]::Max(1, $items.Count))
        Rename-VM -VM $vm -NewName "$($item[1])"
        $cut += @(SvmEnforceSwitchScope (Get-VM -Id $vm.Id))
        $done++
    }
    return @{ disconnected = [string[]]@($cut | Select-Object -Unique) }
}

function Svm-DeleteVm {
    param($a)
    $vm = SvmVm $a
    if ("$($vm.State)" -ne 'Off' -and "$($vm.State)" -ne 'Saved') {
        throw 'Turn the virtual machine off before deleting it.'
    }
    $files = @()
    if ($a.delete_disks) {
        # Only files this VM owns: the attached disk plus the checkpoint
        # (.avhd/.avhdx) chain below it. A parent of a regular differencing
        # disk may be shared with other VMs and is never touched.
        foreach ($drive in @(Get-VMHardDiskDrive -VM $vm)) {
            $path = "$($drive.Path)"
            $guard = 0
            while ($path -and $guard -lt 64 -and (Test-Path -LiteralPath $path -PathType Leaf)) {
                $guard++
                $files += $path
                if ($path -notmatch '\.avhdx?$') { break }
                try { $path = "$((Get-VHD -Path $path).ParentPath)" } catch { break }
            }
        }
    }
    SvmProgress 'Deleting virtual machine' 'Removing configuration' 30
    Remove-VM -VM $vm -Force

    $left = @()
    if ($files.Count -gt 0) {
        SvmProgress 'Deleting virtual machine' 'Deleting virtual hard disks' 60
        # Hyper-V may briefly hold the files while it discards checkpoints.
        $pending = @($files)
        for ($attempt = 0; $attempt -lt 20 -and $pending.Count -gt 0; $attempt++) {
            if ($attempt -gt 0) { Start-Sleep -Milliseconds 750 }
            $pending = @(foreach ($file in $pending) {
                if (Test-Path -LiteralPath $file) {
                    try { Remove-Item -LiteralPath $file -Force } catch { $file }
                }
            })
        }
        $left = $pending
    }
    return @{ not_deleted = [string[]]$left }
}

# Export-VM and Export-VMSnapshot name the export folder after the virtual
# machine, and folder separators are not valid there. Exports therefore run
# under the plain name, and the full name is restored afterwards.
function SvmExport($vm, $target, $checkpointId) {
    if (-not (Test-Path -LiteralPath $target -PathType Container)) { New-Item -ItemType Directory -Force -Path $target | Out-Null }
    $original = "$($vm.Name)"
    $segments = @($original -split '/' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    $plain = $original
    if ($segments.Count -gt 0) { $plain = SvmSafeFileName $segments[$segments.Count - 1] }
    $folder = Join-Path $target $plain
    if (Test-Path -LiteralPath $folder) {
        throw "The folder '$folder' already exists. Choose another destination."
    }
    $renamed = $false
    try {
        if ($plain -cne $original) { Rename-VM -VM $vm -NewName $plain; $renamed = $true }
        $current = Get-VM -Id $vm.Id
        if ($checkpointId) {
            Export-VMSnapshot -VMSnapshot (SvmSnapshot $current $checkpointId) -Path $target
        } else {
            Export-VM -VM $current -Path $target
        }
    } finally {
        if ($renamed) { Rename-VM -VM (Get-VM -Id $vm.Id) -NewName $original }
    }
    return $folder
}

function Svm-ExportVm {
    param($a)
    $vm = SvmVm $a
    return @{ path = (SvmExport $vm "$($a.path)" $null) }
}

function Svm-ImportVm {
    param($a)
    $path = "$($a.path)"
    if (Test-Path -LiteralPath $path -PathType Container) {
        $pattern = '^[0-9A-Fa-f]{8}(-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}\.(vmcx|xml)$'
        $config = @(Get-ChildItem -LiteralPath $path -Recurse -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match $pattern -and $_.FullName -notmatch '\\Snapshots\\' }) | Select-Object -First 1
        if (-not $config) { throw 'No virtual machine configuration (.vmcx) was found in that folder.' }
        $path = $config.FullName
    } elseif (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "The path '$path' does not exist."
    }
    $copy = ("$($a.mode)" -eq 'Restore' -or "$($a.mode)" -eq 'Copy')
    $newId = ("$($a.mode)" -eq 'Copy')
    SvmProgress 'Importing virtual machine' 'Checking compatibility' 10
    if ($copy) {
        $report = Compare-VM -Path $path -Copy -GenerateNewId:$newId
    } else {
        $report = Compare-VM -Path $path
    }
    $notes = @()
    foreach ($issue in @($report.Incompatibilities)) {
        if ($issue.MessageId -eq 33012 -and $issue.Source) {
            # The virtual switch does not exist on this host.
            Disconnect-VMNetworkAdapter -VMNetworkAdapter $issue.Source
            $notes += 'A network adapter was disconnected because its virtual switch does not exist on this computer.'
        }
    }
    SvmProgress 'Importing virtual machine' 'Importing' 40
    $vm = Import-VM -CompatibilityReport $report
    return @{ id = "$($vm.Id)"; name = "$($vm.Name)"; notes = [string[]]$notes }
}

# ---------------------------------------------------------------------------
# Templates (full copies of a virtual machine)

$global:SvmTemplateMarker = 'super-v-template.txt'

function SvmIsTemplateFolder([string]$path) {
    return [bool]($path -and (Test-Path -LiteralPath (Join-Path $path $global:SvmTemplateMarker) -PathType Leaf))
}

# Deletes a template's folder. Only a folder this application marked as a
# template is ever deleted.
function SvmRemoveTemplateFolder([string]$path) {
    if (-not (Test-Path -LiteralPath $path)) { return }
    $full = [IO.Path]::GetFullPath($path).TrimEnd('\')
    if ($full.Length -le 3 -or -not (SvmIsTemplateFolder $full)) {
        throw "'$path' is not a template folder of this application; it was left alone."
    }
    Remove-Item -LiteralPath $full -Recurse -Force
}

function SvmFolderSize([string]$path) {
    $sum = (Get-ChildItem -LiteralPath $path -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    if ($null -eq $sum) { return [uint64]0 }
    return [uint64]$sum
}

function Svm-CaptureTemplate {
    param($a)
    $vm = SvmVm $a
    SvmRequireOff $vm 'Saving a full template'
    $target = "$($a.path)".TrimEnd('\')
    if (-not $target) { throw 'A folder for the template is required.' }
    $staging = $target
    if (Test-Path -LiteralPath $target) {
        if (-not $a.replace) { throw "The folder '$target' already exists." }
        if (-not (SvmIsTemplateFolder $target)) { throw "'$target' exists and is not a template; choose another folder." }
        # The new copy is made next to the old one, which is only replaced
        # once the new one is complete.
        $staging = "$target.new"
        if (Test-Path -LiteralPath $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
    }
    New-Item -ItemType Directory -Force -Path $staging | Out-Null
    try {
        SvmProgress 'Saving template' 'Copying the virtual machine' 10
        SvmExport $vm $staging $null | Out-Null
        Set-Content -LiteralPath (Join-Path $staging $global:SvmTemplateMarker) -Encoding UTF8 -Value "Template of Super-V Manager, made from '$($vm.Name)' on $(Get-Date -Format s). Deleting the template in the application deletes this folder."
    } catch {
        $failure = $_
        try { Remove-Item -LiteralPath $staging -Recurse -Force } catch { }
        throw $failure
    }
    if ($staging -ne $target) {
        SvmProgress 'Saving template' 'Replacing the previous copy' 90
        SvmRemoveTemplateFolder $target
        Rename-Item -LiteralPath $staging -NewName (Split-Path -Leaf $target)
    }
    return @{ path = $target; size = (SvmFolderSize $target) }
}

function Svm-DeleteTemplate {
    param($a)
    SvmRemoveTemplateFolder "$($a.path)"
    return $null
}

function Svm-CreateFromTemplate {
    param($a)
    $source = "$($a.template_path)"
    if (-not (SvmIsTemplateFolder $source)) { throw "The template's files were not found in '$source'." }
    $pattern = '^[0-9A-Fa-f]{8}(-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}\.(vmcx|xml)$'
    $config = @(Get-ChildItem -LiteralPath $source -Recurse -File -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match $pattern -and $_.FullName -notmatch '\\Snapshots\\' }) | Select-Object -First 1
    if (-not $config) { throw 'The template holds no virtual machine configuration.' }

    $segments = @("$($a.name)" -split '/' | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    if ($segments.Count -eq 0) { throw 'A virtual machine name is required.' }
    $fullName = $segments -join '/'
    $leaf = SvmSafeFileName $segments[$segments.Count - 1]
    $dir = "$($a.base_path)"
    if (-not $dir) { $dir = "$((Get-VMHost).VirtualMachinePath)" }
    for ($i = 0; $i -lt $segments.Count - 1; $i++) { $dir = Join-Path $dir (SvmSafeFileName $segments[$i]) }
    $vmDir = Join-Path $dir $leaf
    if ((Test-Path -LiteralPath $vmDir) -and @(Get-ChildItem -LiteralPath $vmDir -Force).Count -gt 0) {
        throw "The folder '$vmDir' already exists and is not empty. Choose another name."
    }
    SvmRequireSwitchInScope "$($a.switch_name)" $fullName

    SvmProgress 'Creating from template' 'Checking compatibility' 5
    $vhdDir = Join-Path $vmDir 'Virtual Hard Disks'
    $report = Compare-VM -Path $config.FullName -Copy -GenerateNewId -VirtualMachinePath $vmDir -VhdDestinationPath $vhdDir -SnapshotFilePath $vmDir -SmartPagingFilePath $vmDir
    foreach ($issue in @($report.Incompatibilities)) {
        if ($issue.MessageId -eq 33012 -and $issue.Source) { Disconnect-VMNetworkAdapter -VMNetworkAdapter $issue.Source }
    }
    SvmProgress 'Creating from template' 'Copying the disks' 15
    $vm = Import-VM -CompatibilityReport $report
    try {
        SvmProgress 'Creating from template' 'Applying settings' 85
        Rename-VM -VM $vm -NewName $fullName
        $vm = Get-VM -Id $vm.Id
        if ([int]$a.processor_count -gt 0) { Set-VMProcessor -VM $vm -Count ([int]$a.processor_count) }
        if ([int64]$a.memory_startup -gt 0) {
            $startup = [int64]$a.memory_startup
            if ($a.dynamic_memory) {
                $memory = Get-VMMemory -VM $vm
                $minimum = [math]::Min([int64]$memory.Minimum, $startup)
                $maximum = [math]::Max([int64]$memory.Maximum, $startup)
                Set-VMMemory -VM $vm -DynamicMemoryEnabled $true -MinimumBytes $minimum -StartupBytes $startup -MaximumBytes $maximum
            } else {
                Set-VMMemory -VM $vm -DynamicMemoryEnabled $false -StartupBytes $startup
            }
        }
        foreach ($nic in @(Get-VMNetworkAdapter -VM $vm)) {
            if ($a.switch_name) {
                Connect-VMNetworkAdapter -VMNetworkAdapter $nic -SwitchName "$($a.switch_name)"
            } elseif ($nic.SwitchName) {
                Disconnect-VMNetworkAdapter -VMNetworkAdapter $nic
            }
        }
        if ($a.start_after_creation) { Start-VM -VM $vm }
    } catch {
        $failure = $_
        try { Remove-VM -VM $vm -Force } catch { }
        try { Remove-Item -LiteralPath $vmDir -Recurse -Force } catch { }
        throw $failure
    }
    return @{ id = "$($vm.Id)" }
}

# ---------------------------------------------------------------------------
# Checkpoints

function Svm-Checkpoint {
    param($a)
    $vm = SvmVm $a
    $name = "$($a.checkpoint_name)".Trim()
    if ($name) { Checkpoint-VM -VM $vm -SnapshotName $name } else { Checkpoint-VM -VM $vm }
    return $null
}

function Svm-ApplyCheckpoint {
    param($a)
    $vm = SvmVm $a
    Restore-VMSnapshot -VMSnapshot (SvmSnapshot $vm $a.checkpoint_id) -Confirm:$false
    return $null
}

function Svm-RenameCheckpoint {
    param($a)
    $vm = SvmVm $a
    $newName = "$($a.new_name)".Trim()
    if (-not $newName) { throw 'A name is required.' }
    Rename-VMSnapshot -VMSnapshot (SvmSnapshot $vm $a.checkpoint_id) -NewName $newName
    return $null
}

function Svm-DeleteCheckpoint {
    param($a)
    $vm = SvmVm $a
    $snap = SvmSnapshot $vm $a.checkpoint_id
    if ($a.include_children) {
        Remove-VMSnapshot -VMSnapshot $snap -IncludeAllChildSnapshots -Confirm:$false
    } else {
        Remove-VMSnapshot -VMSnapshot $snap -Confirm:$false
    }
    return $null
}

function Svm-ExportCheckpoint {
    param($a)
    $vm = SvmVm $a
    # Fails early, before any renaming, if the checkpoint is gone.
    SvmSnapshot $vm $a.checkpoint_id | Out-Null
    return @{ path = (SvmExport $vm "$($a.path)" $a.checkpoint_id) }
}

# ---------------------------------------------------------------------------
# Settings. Only values that actually changed are sent to Hyper-V, so
# unrelated fields that cannot change while running never cause an error.

function Svm-SetProcessor {
    param($a)
    $vm = SvmVm $a
    $s = $a.settings
    $current = Get-VMProcessor -VM $vm
    if ([int]$current.Count -ne [int]$s.count) { Set-VMProcessor -VM $vm -Count ([int]$s.count) }
    if ([bool]$current.ExposeVirtualizationExtensions -ne [bool]$s.nested_virtualization) {
        Set-VMProcessor -VM $vm -ExposeVirtualizationExtensions ([bool]$s.nested_virtualization)
    }
    if ([bool]$current.CompatibilityForMigrationEnabled -ne [bool]$s.compatibility_for_migration) {
        Set-VMProcessor -VM $vm -CompatibilityForMigrationEnabled ([bool]$s.compatibility_for_migration)
    }
    if ([int]$current.Reserve -ne [int]$s.reserve -or [int]$current.Maximum -ne [int]$s.maximum -or
        [int]$current.RelativeWeight -ne [int]$s.relative_weight) {
        Set-VMProcessor -VM $vm -Reserve ([int]$s.reserve) -Maximum ([int]$s.maximum) -RelativeWeight ([int]$s.relative_weight)
    }
    return $null
}

function Svm-SetMemory {
    param($a)
    $vm = SvmVm $a
    $s = $a.settings
    $current = Get-VMMemory -VM $vm
    $dynamic = [bool]$s.dynamic
    if ([bool]$current.DynamicMemoryEnabled -ne $dynamic) {
        if ($dynamic) {
            Set-VMMemory -VM $vm -DynamicMemoryEnabled $true -StartupBytes ([int64]$s.startup) -MinimumBytes ([int64]$s.minimum) -MaximumBytes ([int64]$s.maximum)
        } else {
            Set-VMMemory -VM $vm -DynamicMemoryEnabled $false -StartupBytes ([int64]$s.startup)
        }
        $current = Get-VMMemory -VM $vm
    }
    if ([uint64]$current.Startup -ne [uint64]$s.startup) { Set-VMMemory -VM $vm -StartupBytes ([int64]$s.startup) }
    if ($dynamic) {
        if ([uint64]$current.Minimum -ne [uint64]$s.minimum -or [uint64]$current.Maximum -ne [uint64]$s.maximum) {
            Set-VMMemory -VM $vm -MinimumBytes ([int64]$s.minimum) -MaximumBytes ([int64]$s.maximum)
        }
        if ([int]$current.Buffer -ne [int]$s.buffer) { Set-VMMemory -VM $vm -Buffer ([int]$s.buffer) }
    }
    if ([int]$current.Priority -ne [int]$s.priority) { Set-VMMemory -VM $vm -Priority ([int]$s.priority) }
    return $null
}

function Svm-SetGeneral {
    param($a)
    $vm = SvmVm $a
    $s = $a.settings
    if ("$($vm.Notes)" -cne "$($s.notes)") { Set-VM -VM $vm -Notes "$($s.notes)" }
    if ("$($vm.AutomaticStartAction)" -ne "$($s.automatic_start_action)" -or [int]$vm.AutomaticStartDelay -ne [int]$s.automatic_start_delay) {
        Set-VM -VM $vm -AutomaticStartAction "$($s.automatic_start_action)" -AutomaticStartDelay ([int]$s.automatic_start_delay)
    }
    if ("$($vm.AutomaticStopAction)" -ne "$($s.automatic_stop_action)") {
        Set-VM -VM $vm -AutomaticStopAction "$($s.automatic_stop_action)"
    }
    if ("$($vm.CheckpointType)" -ne "$($s.checkpoint_type)") { Set-VM -VM $vm -CheckpointType "$($s.checkpoint_type)" }
    if ([bool]$vm.AutomaticCheckpointsEnabled -ne [bool]$s.automatic_checkpoints) {
        Set-VM -VM $vm -AutomaticCheckpointsEnabled ([bool]$s.automatic_checkpoints)
    }
    return $null
}

function Svm-SetSecureBoot {
    param($a)
    $vm = SvmVm $a
    if ([int]$vm.Generation -ne 2) { throw 'Secure Boot is only available on generation 2 virtual machines.' }
    if ($a.enabled) {
        $template = "$($a.template)"
        if (-not $template) { $template = 'MicrosoftWindows' }
        Set-VMFirmware -VM $vm -EnableSecureBoot On -SecureBootTemplate $template
    } else {
        Set-VMFirmware -VM $vm -EnableSecureBoot Off
    }
    return $null
}

function Svm-SetBootOrder {
    param($a)
    $vm = SvmVm $a
    $order = @($a.order)
    if ([int]$vm.Generation -eq 2) {
        $current = @((Get-VMFirmware -VM $vm).BootOrder)
        if ($order.Count -ne $current.Count) { throw 'The boot order changed in the meantime. Try again.' }
        $new = @(foreach ($index in $order) { $current[[int]$index] })
        Set-VMFirmware -VM $vm -BootOrder $new
    } else {
        $current = @((Get-VMBios -VM $vm).StartupOrder)
        if ($order.Count -ne $current.Count) { throw 'The boot order changed in the meantime. Try again.' }
        $new = @(foreach ($index in $order) { $current[[int]$index] })
        Set-VMBios -VM $vm -StartupOrder $new
    }
    return $null
}

function Svm-SetTpm {
    param($a)
    $vm = SvmVm $a
    if ($a.enabled) {
        $protector = Get-VMKeyProtector -VM $vm
        if (-not $protector -or $protector.Length -le 4) { Set-VMKeyProtector -VM $vm -NewLocalKeyProtector }
        Enable-VMTPM -VM $vm
    } else {
        Disable-VMTPM -VM $vm
    }
    return $null
}

function Svm-SetIntegrationService {
    param($a)
    $vm = SvmVm $a
    $service = @(Get-VMIntegrationService -VM $vm) | Where-Object { "$($_.Id)" -eq "$($a.service_id)" } | Select-Object -First 1
    if (-not $service) { throw 'The integration service was not found.' }
    if ($a.enabled) {
        Enable-VMIntegrationService -VMIntegrationService $service
    } else {
        Disable-VMIntegrationService -VMIntegrationService $service
    }
    return $null
}

# ---------------------------------------------------------------------------
# Storage

function Svm-AddDisk {
    param($a)
    Add-VMHardDiskDrive -VM (SvmVm $a) -Path "$($a.path)"
    return $null
}

function Svm-RemoveDisk {
    param($a)
    $vm = SvmVm $a
    Remove-VMHardDiskDrive -VMHardDiskDrive (SvmHardDisk $vm $a.slot)
    return $null
}

function Svm-AddDvd {
    param($a)
    $vm = SvmVm $a
    if ($a.path) { Add-VMDvdDrive -VM $vm -Path "$($a.path)" } else { Add-VMDvdDrive -VM $vm }
    return $null
}

function Svm-SetDvdMedia {
    param($a)
    $vm = SvmVm $a
    $drive = SvmDvd $vm $a.slot
    if ($a.path) {
        Set-VMDvdDrive -VMDvdDrive $drive -Path "$($a.path)"
    } else {
        Set-VMDvdDrive -VMDvdDrive $drive -Path $null
    }
    return $null
}

function Svm-RemoveDvd {
    param($a)
    $vm = SvmVm $a
    Remove-VMDvdDrive -VMDvdDrive (SvmDvd $vm $a.slot)
    return $null
}

function Svm-AddScsiController {
    param($a)
    Add-VMScsiController -VM (SvmVm $a)
    return $null
}

# ---------------------------------------------------------------------------
# Networking

function Svm-AddNic {
    param($a)
    $vm = SvmVm $a
    SvmRequireSwitchInScope "$($a.switch_name)" "$($vm.Name)"
    if ($a.switch_name) {
        Add-VMNetworkAdapter -VM $vm -SwitchName "$($a.switch_name)"
    } else {
        Add-VMNetworkAdapter -VM $vm
    }
    return $null
}

function Svm-RemoveNic {
    param($a)
    $vm = SvmVm $a
    Remove-VMNetworkAdapter -VMNetworkAdapter (SvmNic $vm $a.nic_id)
    return $null
}

function Svm-SetNic {
    param($a)
    $vm = SvmVm $a
    $nic = SvmNic $vm $a.nic_id
    $c = $a.config

    if ("$($nic.SwitchName)" -ne "$($c.switch_name)") {
        if ($c.switch_name) {
            SvmRequireSwitchInScope "$($c.switch_name)" "$($vm.Name)"
            Connect-VMNetworkAdapter -VMNetworkAdapter $nic -SwitchName "$($c.switch_name)"
        } else {
            Disconnect-VMNetworkAdapter -VMNetworkAdapter $nic
        }
    }

    $currentVlan = $null
    try {
        $setting = $nic.VlanSetting
        if ($setting -and "$($setting.OperationMode)" -eq 'Access') { $currentVlan = [int]$setting.AccessVlanId }
    } catch { }
    if ($null -ne $c.vlan_id) {
        if ($currentVlan -ne [int]$c.vlan_id) { Set-VMNetworkAdapterVlan -VMNetworkAdapter $nic -Access -VlanId ([int]$c.vlan_id) }
    } elseif ($null -ne $currentVlan) {
        Set-VMNetworkAdapterVlan -VMNetworkAdapter $nic -Untagged
    }

    if ($c.dynamic_mac) {
        if (-not $nic.DynamicMacAddressEnabled) { Set-VMNetworkAdapter -VMNetworkAdapter $nic -DynamicMacAddress }
    } else {
        $mac = ("$($c.mac_address)" -replace '[^0-9A-Fa-f]', '').ToUpper()
        if ($mac.Length -ne 12) { throw 'A static MAC address needs 12 hexadecimal digits.' }
        if ($nic.DynamicMacAddressEnabled -or "$($nic.MacAddress)".ToUpper() -ne $mac) {
            Set-VMNetworkAdapter -VMNetworkAdapter $nic -StaticMacAddress $mac
        }
    }

    $spoofing = ("$($nic.MacAddressSpoofing)" -eq 'On')
    if ($spoofing -ne [bool]$c.mac_spoofing) {
        if ($c.mac_spoofing) {
            Set-VMNetworkAdapter -VMNetworkAdapter $nic -MacAddressSpoofing On
        } else {
            Set-VMNetworkAdapter -VMNetworkAdapter $nic -MacAddressSpoofing Off
        }
    }
    return $null
}

# The networks Windows' Host Network Service looks after. It makes a virtual
# switch for each: the Default Switch, the one of the Windows Subsystem for
# Linux, those of Windows Sandbox and of containers. Empty where the
# service is not there or does not answer.
function SvmHostNetworks {
    try { return @(Get-HnsNetwork -ErrorAction Stop) } catch { return @() }
}

# Who made a switch for its own use, or '' for an ordinary one. Whoever
# made it depends on it: without its switch, WSL has no network until it is
# restarted. Such a switch is never removed, renamed or restricted here.
function SvmSwitchOwner {
    param($switch, $networks)
    $id = "$($switch.Id)".ToLower()
    $name = "$($switch.Name)"
    if ($name -eq 'WSL' -or $name -like 'WSL (*') { return 'WSL' }
    # The two networks WSL makes always have these ids, whatever they are called.
    if ($id -eq 'b95d0c5e-57d4-412b-b571-18a81a16e005' -or $id -eq '790e58b4-7939-4434-9358-89ae7ddbe87e') { return 'WSL' }
    if ($id -eq 'c08cb7b8-9b3c-408e-8e30-5e16a3aeb444' -or $name -eq 'Default Switch') { return 'Windows' }
    foreach ($network in @($networks)) {
        if (-not $network) { continue }
        $same = "$($network.ID)".ToLower() -eq $id -or "$($network.SwitchGuid)".ToLower() -eq $id
        if ($same -or ("$($network.Name)" -and "$($network.Name)" -eq $name)) { return 'Windows' }
    }
    return ''
}

# Stops with an error if `switch` is not the user's to change.
function SvmAssertOwnSwitch {
    param($switch)
    $owner = SvmSwitchOwner $switch (SvmHostNetworks)
    if ($owner) { throw "The switch ""$($switch.Name)"" belongs to $owner and is left as it is." }
}

function Svm-Switches {
    param($a)
    $networks = SvmHostNetworks
    $switches = @(foreach ($sw in @(Get-VMSwitch)) {
        [ordered]@{
            id                  = "$($sw.Id)"
            name                = "$($sw.Name)"
            kind                = "$($sw.SwitchType)"
            net_adapter         = "$($sw.NetAdapterInterfaceDescription)"
            allow_management_os = [bool]$sw.AllowManagementOS
            notes               = "$($sw.Notes)"
            managed_by          = "$(SvmSwitchOwner $sw $networks)"
        }
    })
    return @{ switches = $switches }
}

function Svm-NetAdapters {
    param($a)
    $adapters = @(foreach ($adapter in @(Get-NetAdapter -Physical -ErrorAction SilentlyContinue)) {
        [ordered]@{
            name        = "$($adapter.Name)"
            description = "$($adapter.InterfaceDescription)"
            status      = "$($adapter.Status)"
        }
    })
    return @{ adapters = $adapters }
}

function Svm-CreateSwitch {
    param($a)
    $name = "$($a.name)".Trim()
    if (-not $name) { throw 'A switch name is required.' }
    switch ("$($a.kind)") {
        'External' {
            if (-not $a.net_adapter) { throw 'Choose the physical network adapter to bridge.' }
            New-VMSwitch -Name $name -NetAdapterName "$($a.net_adapter)" -AllowManagementOS ([bool]$a.allow_management_os) | Out-Null
        }
        'Internal' { New-VMSwitch -Name $name -SwitchType Internal | Out-Null }
        default { New-VMSwitch -Name $name -SwitchType Private | Out-Null }
    }
    if ($a.notes) { Set-VMSwitch -Name $name -Notes "$($a.notes)" }
    return $null
}

function Svm-SetSwitchNotes {
    param($a)
    $switch = Get-VMSwitch -Id (SvmGuid $a.id)
    SvmAssertOwnSwitch $switch
    Set-VMSwitch -VMSwitch $switch -Notes "$($a.notes)"
    # The notes say which folder the switch belongs to. Virtual machines
    # outside that folder may no longer use it.
    $switch = Get-VMSwitch -Id $switch.Id
    $scope = SvmSwitchFolder $switch
    $cut = @()
    if ($scope) {
        foreach ($nic in @(Get-VMNetworkAdapter -VMName * -ErrorAction SilentlyContinue | Where-Object { $_.SwitchId -eq $switch.Id })) {
            if (-not (SvmWithin (SvmFolderOf "$($nic.VMName)") $scope)) {
                Disconnect-VMNetworkAdapter -VMNetworkAdapter $nic
                $cut += "$($nic.VMName)"
            }
        }
    }
    return @{ disconnected_vms = [string[]]@($cut | Select-Object -Unique) }
}

# Brings the virtual switches back to a known state: removes the ones named
# in `remove` (their virtual machines are moved to `reconnect_to`, or left
# unconnected if that is empty) and creates the ones in `ensure` that are
# missing. Each entry of `ensure` is a [name, kind] pair.
function Svm-ResetSwitches {
    param($a)
    $target = "$($a.reconnect_to)"
    if ($target -and -not @(Get-VMSwitch -Name $target -ErrorAction SilentlyContinue)) { $target = '' }
    $remove = @($a.remove)
    $networks = SvmHostNetworks
    $done = 0
    foreach ($id in $remove) {
        $switch = $null
        try { $switch = Get-VMSwitch -Id (SvmGuid $id) -ErrorAction Stop } catch { }
        $done++
        if (-not $switch) { continue }
        # The switch Windows provides, and those other programs made for
        # themselves (WSL's, for one), are never removed, whatever was asked.
        if (SvmSwitchOwner $switch $networks) { continue }
        SvmProgress 'Resetting virtual switches' "Removing $($switch.Name)" (80 * $done / [math]::Max(1, $remove.Count))
        foreach ($nic in @(Get-VMNetworkAdapter -VMName * -ErrorAction SilentlyContinue | Where-Object { $_.SwitchId -eq $switch.Id })) {
            if ($target) {
                Connect-VMNetworkAdapter -VMNetworkAdapter $nic -SwitchName $target
            } else {
                Disconnect-VMNetworkAdapter -VMNetworkAdapter $nic
            }
        }
        Remove-VMSwitch -VMSwitch $switch -Force
    }
    SvmProgress 'Resetting virtual switches' 'Creating the standard switches' 85
    foreach ($item in @($a.ensure)) {
        $name = "$($item[0])"
        $kind = "$($item[1])"
        if (-not $name -or $kind -notin @('Internal', 'Private')) { continue }
        $existing = @(Get-VMSwitch -Name $name -ErrorAction SilentlyContinue | Where-Object { "$($_.SwitchType)" -eq $kind })
        if ($existing.Count -eq 0) { New-VMSwitch -Name $name -SwitchType $kind | Out-Null }
    }
    return $null
}

function Svm-RemoveSwitch {
    param($a)
    $switch = Get-VMSwitch -Id (SvmGuid $a.id)
    SvmAssertOwnSwitch $switch
    Remove-VMSwitch -VMSwitch $switch -Force
    return $null
}

function Svm-RenameSwitch {
    param($a)
    $newName = "$($a.new_name)".Trim()
    if (-not $newName) { throw 'A name is required.' }
    $switch = Get-VMSwitch -Id (SvmGuid $a.id)
    SvmAssertOwnSwitch $switch
    Rename-VMSwitch -VMSwitch $switch -NewName $newName
    return $null
}

# ---------------------------------------------------------------------------
# Virtual hard disks

function Svm-VhdInfo {
    param($a)
    return SvmVhdInfo (Get-VHD -Path "$($a.path)")
}

function Svm-CreateVhd {
    param($a)
    $path = "$($a.path)"
    if (Test-Path -LiteralPath $path) { throw "The file '$path' already exists." }
    $parentDir = Split-Path -Parent $path
    if ($parentDir -and -not (Test-Path -LiteralPath $parentDir)) { New-Item -ItemType Directory -Force -Path $parentDir | Out-Null }
    switch ("$($a.kind)") {
        'Fixed' { New-VHD -Path $path -SizeBytes ([uint64]$a.size) -Fixed | Out-Null }
        'Differencing' {
            if (-not $a.parent_path) { throw 'A differencing disk needs a parent disk.' }
            New-VHD -Path $path -ParentPath "$($a.parent_path)" -Differencing | Out-Null
        }
        default { New-VHD -Path $path -SizeBytes ([uint64]$a.size) -Dynamic | Out-Null }
    }
    return $null
}

function Svm-ResizeVhd {
    param($a)
    Resize-VHD -Path "$($a.path)" -SizeBytes ([uint64]$a.size)
    return $null
}

function Svm-ConvertVhd {
    param($a)
    $destination = "$($a.destination)"
    if (Test-Path -LiteralPath $destination) { throw "The file '$destination' already exists." }
    if ("$($a.kind)" -eq 'Fixed') {
        Convert-VHD -Path "$($a.path)" -DestinationPath $destination -VHDType Fixed
    } else {
        Convert-VHD -Path "$($a.path)" -DestinationPath $destination -VHDType Dynamic
    }
    return $null
}

function Svm-CompactVhd {
    param($a)
    $path = "$($a.path)"
    $vhd = Get-VHD -Path $path
    if ($vhd.Attached) {
        # In use (attached to a running VM or mounted): only a quick pass is possible.
        Optimize-VHD -Path $path -Mode Quick
        return $null
    }
    # A full compaction needs the disk mounted read-only so free space can be found.
    Mount-VHD -Path $path -ReadOnly
    try {
        Optimize-VHD -Path $path -Mode Full
    } finally {
        Dismount-VHD -Path $path
    }
    return $null
}

function Svm-MergeVhd {
    param($a)
    $path = "$($a.path)"
    $vhd = Get-VHD -Path $path
    if ("$($vhd.VhdType)" -ne 'Differencing') { throw 'Only differencing disks can be merged into their parent.' }
    Merge-VHD -Path $path -DestinationPath "$($vhd.ParentPath)"
    return $null
}

function SvmVolumesOfDisk($diskNumber, $assignLetters) {
    $volumes = @()
    foreach ($partition in @(Get-Partition -DiskNumber $diskNumber -ErrorAction SilentlyContinue)) {
        $letter = $partition.DriveLetter
        $hasLetter = ($letter -and [int][char]$letter -ne 0)
        if (-not $hasLetter -and $assignLetters -and [uint64]$partition.Size -gt 1GB -and
            "$($partition.Type)" -notmatch 'System|Reserved|Recovery|Unknown') {
            try {
                Add-PartitionAccessPath -DiskNumber $diskNumber -PartitionNumber $partition.PartitionNumber -AssignDriveLetter
                $partition = Get-Partition -DiskNumber $diskNumber -PartitionNumber $partition.PartitionNumber
                $letter = $partition.DriveLetter
                $hasLetter = ($letter -and [int][char]$letter -ne 0)
            } catch { }
        }
        if (-not $hasLetter) { continue }
        $volume = $null
        try { $volume = Get-Volume -DriveLetter $letter } catch { }
        $volumes += [ordered]@{
            root        = "$($letter):\"
            label       = "$($volume.FileSystemLabel)"
            file_system = "$($volume.FileSystem)"
            size        = [uint64]$partition.Size
        }
    }
    return , $volumes
}

function Svm-MountVhd {
    param($a)
    $path = "$($a.path)"
    if ($a.read_only) {
        $mounted = Mount-VHD -Path $path -ReadOnly -Passthru
    } else {
        $mounted = Mount-VHD -Path $path -Passthru
    }
    $diskNumber = [int]$mounted.DiskNumber
    Start-Sleep -Milliseconds 600
    $volumes = SvmVolumesOfDisk $diskNumber $true
    return @{ volumes = @($volumes) }
}

function Svm-DismountVhd {
    param($a)
    Dismount-VHD -Path "$($a.path)"
    return $null
}

# ---------------------------------------------------------------------------
# Files: host <-> guest

function SvmGuestServiceInterface($vm) {
    # Integration service names are localized; the component ID is not.
    $services = @(Get-VMIntegrationService -VM $vm)
    $service = $services | Where-Object { "$($_.Id)" -like '*6C09BB55-D683-4DA0-8931-C9BF705F6480' } | Select-Object -First 1
    if (-not $service) { $service = $services | Where-Object { "$($_.Name)" -eq 'Guest Service Interface' } | Select-Object -First 1 }
    return $service
}

function SvmExpandSources($sources) {
    # Returns pairs of (absolute file path, path relative to the drop root).
    $items = @()
    foreach ($source in @($sources)) {
        $source = "$source"
        if (Test-Path -LiteralPath $source -PathType Container) {
            $root = (Get-Item -LiteralPath $source -Force).FullName.TrimEnd('\')
            $rootName = Split-Path -Leaf $root
            foreach ($file in @(Get-ChildItem -LiteralPath $root -Recurse -File -Force)) {
                $relative = $file.FullName.Substring($root.Length).TrimStart('\')
                $items += , @($file.FullName, (Join-Path $rootName $relative))
            }
        } elseif (Test-Path -LiteralPath $source -PathType Leaf) {
            $items += , @((Get-Item -LiteralPath $source -Force).FullName, (Split-Path -Leaf $source))
        } else {
            throw "The file '$source' does not exist."
        }
    }
    return , $items
}

function Svm-SendToGuest {
    param($a)
    $vm = SvmVm $a
    if ("$($vm.State)" -ne 'Running') { throw 'The virtual machine must be running to receive files.' }
    $service = SvmGuestServiceInterface $vm
    if (-not $service) { throw 'This virtual machine does not offer the Guest Service Interface.' }
    if (-not $service.Enabled) {
        SvmProgress 'Sending files' 'Enabling the Guest Service Interface' 0
        Enable-VMIntegrationService -VMIntegrationService $service
        Start-Sleep -Seconds 3
    }
    $destination = "$($a.destination)".Trim()
    if (-not $destination) { throw 'A destination folder inside the guest is required.' }
    # Keep the guest's own path style: "/tmp" for Linux, "C:\Temp" for Windows.
    $separator = '\'
    if ($destination.StartsWith('/')) { $separator = '/' }
    $destination = $destination.TrimEnd('\', '/')
    if (-not $destination) { $destination = $separator }

    $items = SvmExpandSources $a.sources
    $total = [math]::Max(1, $items.Count)
    $done = 0
    foreach ($item in $items) {
        $relative = "$($item[1])"
        if ($separator -eq '/') { $relative = $relative -replace '\\', '/' }
        $target = "$($destination.TrimEnd($separator))$separator$relative"
        SvmProgress 'Sending files' (Split-Path -Leaf $item[0]) (100 * $done / $total)
        Copy-VMFile -VM $vm -SourcePath $item[0] -DestinationPath $target -FileSource Host -CreateFullPath -Force
        $done++
    }
    return @{ copied = [int]$done }
}

function SvmGuestSession($a) {
    $id = SvmGuid $a.id
    $user = "$($a.cred.user)"
    $key = "$id|$user"
    $existing = $global:SvmGuestSessions[$key]
    if ($existing -and "$($existing.State)" -eq 'Opened' -and "$($existing.Availability)" -eq 'Available') { return $existing }
    if ($existing) { try { Remove-PSSession -Session $existing } catch { }; $global:SvmGuestSessions.Remove($key) }
    if (-not $user) { throw 'Guest credentials are required.' }
    $secure = New-Object System.Security.SecureString
    foreach ($char in "$($a.cred.password)".ToCharArray()) { $secure.AppendChar($char) }
    $credential = New-Object System.Management.Automation.PSCredential($user, $secure)
    try {
        $session = New-PSSession -VMId $id -Credential $credential
    } catch {
        $message = "$($_.Exception.Message)"
        throw "Could not open a PowerShell Direct session: $message"
    }
    $global:SvmGuestSessions[$key] = $session
    return $session
}

function Svm-GuestList {
    param($a)
    $session = SvmGuestSession $a
    $path = "$($a.path)"
    $listing = Invoke-Command -Session $session -ArgumentList $path -ScriptBlock {
        param($path)
        $epoch = [datetime]'1970-01-01T00:00:00Z'
        if (-not $path) {
            $entries = @(foreach ($drive in @(Get-PSDrive -PSProvider FileSystem)) {
                if ($drive.Root -match '^[A-Za-z]:\\$') {
                    @{ name = $drive.Root; is_dir = $true; size = [uint64]0; modified = [int64]0 }
                }
            })
            return @{ path = ''; entries = $entries }
        }
        $item = Get-Item -LiteralPath $path -Force -ErrorAction Stop
        $entries = @(foreach ($child in @(Get-ChildItem -LiteralPath $item.FullName -Force -ErrorAction Stop)) {
            $isDir = [bool]$child.PSIsContainer
            $size = [uint64]0
            if (-not $isDir) { $size = [uint64]$child.Length }
            @{
                name     = "$($child.Name)"
                is_dir   = $isDir
                size     = $size
                modified = [int64]($child.LastWriteTimeUtc - $epoch.ToUniversalTime()).TotalSeconds
            }
        })
        return @{ path = "$($item.FullName)"; entries = $entries }
    }
    # Rebuild as plain data: remoting adds PSComputerName / RunspaceId members.
    $entries = @(foreach ($entry in @($listing.entries)) {
        [ordered]@{ name = "$($entry.name)"; is_dir = [bool]$entry.is_dir; size = [uint64]$entry.size; modified = [int64]$entry.modified }
    })
    return [ordered]@{ path = "$($listing.path)"; entries = $entries }
}

function Svm-GuestUpload {
    param($a)
    $session = SvmGuestSession $a
    $destination = "$($a.destination)"
    $sources = @($a.sources)
    $done = 0
    foreach ($source in $sources) {
        SvmProgress 'Uploading' (Split-Path -Leaf "$source") (100 * $done / [math]::Max(1, $sources.Count))
        Copy-Item -ToSession $session -LiteralPath "$source" -Destination $destination -Recurse -Force
        $done++
    }
    return @{ copied = [int]$done }
}

function Svm-GuestDownload {
    param($a)
    $session = SvmGuestSession $a
    $destination = "$($a.destination)"
    if (-not (Test-Path -LiteralPath $destination -PathType Container)) { New-Item -ItemType Directory -Force -Path $destination | Out-Null }
    $sources = @($a.sources)
    $done = 0
    foreach ($source in $sources) {
        SvmProgress 'Downloading' (Split-Path -Leaf "$source") (100 * $done / [math]::Max(1, $sources.Count))
        Copy-Item -FromSession $session -LiteralPath "$source" -Destination $destination -Recurse -Force
        $done++
    }
    return @{ copied = [int]$done }
}

function Svm-GuestDelete {
    param($a)
    $session = SvmGuestSession $a
    Invoke-Command -Session $session -ArgumentList (, @($a.paths)) -ScriptBlock {
        param($paths)
        foreach ($path in $paths) { Remove-Item -LiteralPath "$path" -Recurse -Force -ErrorAction Stop }
    }
    return $null
}

function Svm-GuestMkdir {
    param($a)
    $session = SvmGuestSession $a
    Invoke-Command -Session $session -ArgumentList "$($a.path)" -ScriptBlock {
        param($path)
        New-Item -ItemType Directory -Path $path -ErrorAction Stop | Out-Null
    }
    return $null
}

# ---------------------------------------------------------------------------
# GPU acceleration (GPU partitioning / GPU-P)

function SvmPnpIdFromInstancePath($instancePath) {
    # \\?\PCI#VEN_10DE&DEV_2782&SUBSYS_...&REV_A1#4&2a3b4c5d&0&0008#{064092b3-...}\GPUPARAV
    #   -> PCI\VEN_10DE&DEV_2782&SUBSYS_...&REV_A1\4&2A3B4C5D&0&0008
    $s = "$instancePath" -replace '^\\\\\?\\', ''
    $brace = $s.IndexOf('#{')
    if ($brace -ge 0) { $s = $s.Substring(0, $brace) }
    return ($s -replace '#', '\').ToUpperInvariant()
}

function SvmPartitionableGpus {
    $command = Get-Command -Name Get-VMHostPartitionableGpu -ErrorAction SilentlyContinue
    if (-not $command) { $command = Get-Command -Name Get-VMPartitionableGpu -ErrorAction SilentlyContinue }
    if (-not $command) { return , @() }
    return , @(& $command)
}

function SvmGpuVram($pnpId, $adapterRam) {
    # AdapterRAM is a 32-bit value and saturates at 4 GB; the driver's
    # registry key holds the real figure.
    try {
        $driverKey = "$((Get-PnpDeviceProperty -InstanceId $pnpId -KeyName 'DEVPKEY_Device_Driver' -ErrorAction Stop).Data)"
        if ($driverKey) {
            $regPath = "HKLM:\SYSTEM\CurrentControlSet\Control\Class\$driverKey"
            $value = (Get-ItemProperty -LiteralPath $regPath -ErrorAction Stop).'HardwareInformation.qwMemorySize'
            if ($value) { return [uint64]$value }
        }
    } catch { }
    return [uint64]$adapterRam
}

function Svm-HostGpus {
    param($a)
    $partitionable = @{}
    try {
        foreach ($gpu in (SvmPartitionableGpus)) {
            $partitionable[(SvmPnpIdFromInstancePath "$($gpu.Name)")] = "$($gpu.Name)"
        }
    } catch { }
    $gpus = @(foreach ($controller in @(Get-CimInstance -ClassName Win32_VideoController)) {
        $pnp = "$($controller.PNPDeviceID)"
        # Only physical adapters; skips remote/indirect display drivers.
        if ($pnp -notlike 'PCI\*') { continue }
        $key = $pnp.ToUpperInvariant()
        [ordered]@{
            name           = "$($controller.Name)"
            vendor         = "$($controller.AdapterCompatibility)"
            driver_version = "$($controller.DriverVersion)"
            vram           = (SvmGpuVram $pnp $controller.AdapterRAM)
            pnp_device_id  = $pnp
            instance_path  = "$($partitionable[$key])"
            partitionable  = $partitionable.ContainsKey($key)
        }
    })
    return @{ gpus = $gpus }
}

function SvmGpuDriverPlan($pnpId) {
    # Works out which host driver files a GPU-P guest needs, the same way
    # Windows does: from what the driver registered in its own class key.
    #   store_dirs: driver store folders -> guest System32\HostDriverStore\FileRepository
    #   copies:     loose files the driver declares under CopyToVm* -> guest System32 / SysWOW64
    $driverKey = ''
    try { $driverKey = "$((Get-PnpDeviceProperty -InstanceId $pnpId -KeyName 'DEVPKEY_Device_Driver' -ErrorAction Stop).Data)" } catch { }
    if (-not $driverKey) { throw "No installed driver was found for the GPU ($pnpId)." }
    $regPath = "HKLM:\SYSTEM\CurrentControlSet\Control\Class\$driverKey"
    $key = Get-Item -LiteralPath $regPath -ErrorAction Stop

    $storeRoot = (Join-Path $env:SystemRoot 'System32\DriverStore\FileRepository').TrimEnd('\') + '\'
    $pattern = '(?i)\\DriverStore\\FileRepository\\([^\\]+)\\'
    $references = @()
    foreach ($valueName in $key.GetValueNames()) {
        foreach ($value in @($key.GetValue($valueName))) {
            if ($value -is [string]) { $references += $value }
        }
    }
    try {
        $service = "$((Get-PnpDeviceProperty -InstanceId $pnpId -KeyName 'DEVPKEY_Device_Service' -ErrorAction Stop).Data)"
        if ($service) {
            $systemDriver = Get-CimInstance -ClassName Win32_SystemDriver -Filter "Name='$($service.Replace("'", "\'"))'"
            if ($systemDriver.PathName) { $references = @("$($systemDriver.PathName)") + $references }
        }
    } catch { }

    # Ordered, case-insensitive set; the kernel driver's folder comes first.
    $dirs = New-Object System.Collections.ArrayList
    foreach ($reference in $references) {
        foreach ($match in [regex]::Matches($reference, $pattern)) {
            $dir = $storeRoot + $match.Groups[1].Value
            $known = $false
            foreach ($existing in $dirs) { if ($existing -ieq $dir) { $known = $true; break } }
            if (-not $known -and (Test-Path -LiteralPath $dir -PathType Container)) { [void]$dirs.Add($dir) }
        }
    }
    if ($dirs.Count -eq 0) { throw 'The GPU driver package could not be located in the driver store.' }

    $copies = New-Object System.Collections.ArrayList
    $declared = $false
    $lists = @(
        @('CopyToVmOverwrite', 'System32', $false), @('CopyToVmWhenNewer', 'System32', $true),
        @('CopyToVmOverwriteWow64', 'SysWOW64', $false), @('CopyToVmWhenNewerWow64', 'SysWOW64', $true)
    )
    foreach ($list in $lists) {
        $subKey = Get-Item -LiteralPath "$regPath\$($list[0])" -ErrorAction SilentlyContinue
        if (-not $subKey) { continue }
        $declared = $true
        foreach ($valueName in $subKey.GetValueNames()) {
            # "<file in the driver store>" [, "<name in the guest's system folder>"]
            $parts = @(foreach ($part in @($subKey.GetValue($valueName))) { if ("$part".Trim()) { "$part".Trim() } })
            if ($parts.Count -eq 0) { continue }
            $sourceName = $parts[0]
            $targetName = Split-Path -Leaf $sourceName
            if ($parts.Count -gt 1) { $targetName = $parts[1] }
            foreach ($dir in $dirs) {
                $source = Join-Path $dir $sourceName
                if (Test-Path -LiteralPath $source -PathType Leaf) {
                    [void]$copies.Add([ordered]@{ source = $source; target = (Join-Path $list[1] $targetName); when_newer = [bool]$list[2] })
                    break
                }
            }
        }
    }

    if (-not $declared) {
        # Older drivers do not declare their guest files. Fall back to the
        # (slow) inventory of everything the driver package installed
        # outside the driver store.
        $systemRoot = "$($env:SystemRoot)".TrimEnd('\') + '\'
        foreach ($row in @(Get-CimInstance -ClassName Win32_PNPSignedDriverCIMDataFile)) {
            if ("$($row.Antecedent.DeviceID)" -ine "$pnpId") { continue }
            $path = "$($row.Dependent.Name)"
            if (-not $path.StartsWith($systemRoot, [StringComparison]::OrdinalIgnoreCase)) { continue }
            if ($path.StartsWith($storeRoot, [StringComparison]::OrdinalIgnoreCase)) { continue }
            if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { continue }
            [void]$copies.Add([ordered]@{ source = $path; target = $path.Substring($systemRoot.Length); when_newer = $false })
        }
    }

    $name = ''
    $version = ''
    try {
        $properties = Get-ItemProperty -LiteralPath $regPath
        $name = "$($properties.DriverDesc)"
        $version = "$($properties.DriverVersion)"
    } catch { }
    return [ordered]@{ store_dirs = [string[]]@($dirs); copies = @($copies); name = $name; version = $version }
}

function Svm-GpuDriverPlan {
    param($a)
    return SvmGpuDriverPlan "$($a.pnp_device_id)"
}

function SvmFileVersion($path) {
    try {
        $info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($path)
        return New-Object System.Version -ArgumentList $info.FileMajorPart, $info.FileMinorPart, $info.FileBuildPart, $info.FilePrivatePart
    } catch {
        return New-Object System.Version -ArgumentList 0, 0, 0, 0
    }
}

function SvmRobocopy($source, $destination) {
    $robocopy = Join-Path $env:SystemRoot 'System32\robocopy.exe'
    & $robocopy $source $destination /E /R:1 /W:1 /NFL /NDL /NJH /NJS /NP /NC /NS | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "Copying '$source' failed (robocopy exit code $LASTEXITCODE)." }
}

function SvmInstallGpuDrivers($vm, $pnpId) {
    SvmRequireOff $vm 'Installing GPU drivers'
    SvmProgress 'GPU drivers' 'Collecting host driver files' 5
    $plan = SvmGpuDriverPlan $pnpId

    $disks = @(Get-VMHardDiskDrive -VM $vm | Where-Object { $_.Path -and $null -eq $_.DiskNumber })
    if ($disks.Count -eq 0) { throw 'The virtual machine has no virtual hard disk to install drivers on.' }

    foreach ($disk in $disks) {
        $vhdPath = "$($disk.Path)"
        SvmProgress 'GPU drivers' "Mounting $(Split-Path -Leaf $vhdPath)" 15
        $mounted = Mount-VHD -Path $vhdPath -Passthru
        try {
            Start-Sleep -Milliseconds 800
            $windows = $null
            foreach ($volume in (SvmVolumesOfDisk ([int]$mounted.DiskNumber) $true)) {
                $candidate = Join-Path $volume.root 'Windows'
                if (Test-Path -LiteralPath (Join-Path $candidate 'System32\config\SYSTEM')) { $windows = $candidate; break }
            }
            if (-not $windows) { continue }

            $hostStore = Join-Path $windows 'System32\HostDriverStore\FileRepository'
            New-Item -ItemType Directory -Force -Path $hostStore | Out-Null
            $index = 0
            foreach ($dir in $plan.store_dirs) {
                $name = Split-Path -Leaf $dir
                SvmProgress 'GPU drivers' "Copying $name" (20 + 60 * $index / [math]::Max(1, $plan.store_dirs.Count))
                # Remove older versions of the same driver package.
                $prefix = $name -replace '_[0-9A-Fa-f]+$', ''
                foreach ($old in @(Get-ChildItem -LiteralPath $hostStore -Directory -ErrorAction SilentlyContinue)) {
                    if ($old.Name -ne $name -and ($old.Name -replace '_[0-9A-Fa-f]+$', '') -eq $prefix) {
                        Remove-Item -LiteralPath $old.FullName -Recurse -Force -ErrorAction SilentlyContinue
                    }
                }
                SvmRobocopy $dir (Join-Path $hostStore $name)
                $index++
            }
            SvmProgress 'GPU drivers' 'Copying system files' 85
            foreach ($copy in $plan.copies) {
                $target = Join-Path $windows $copy.target
                $targetDir = Split-Path -Parent $target
                if (-not (Test-Path -LiteralPath $targetDir)) { New-Item -ItemType Directory -Force -Path $targetDir | Out-Null }
                if ($copy.when_newer -and (Test-Path -LiteralPath $target -PathType Leaf)) {
                    # Shared loaders (OpenCL, Vulkan): keep the guest's copy if it is newer.
                    if ((SvmFileVersion $target) -gt (SvmFileVersion $copy.source)) { continue }
                }
                Copy-Item -LiteralPath $copy.source -Destination $target -Force
            }
            SvmProgress 'GPU drivers' 'Finishing' 95
            return @{ installed = $true; disk = $vhdPath; driver = "$($plan.name) $($plan.version)" }
        } finally {
            Dismount-VHD -Path $vhdPath
        }
    }
    throw 'No Windows installation was found on the virtual machine''s disks. Driver installation supports Windows guests with unencrypted system disks; install Windows first, or suspend BitLocker in the guest.'
}

function Svm-EnableGpu {
    param($a)
    $vm = SvmVm $a
    SvmRequireOff $vm 'Enabling GPU acceleration'
    if (-not (Get-Command -Name Add-VMGpuPartitionAdapter -ErrorAction SilentlyContinue)) {
        throw 'This version of Windows does not support GPU partitioning.'
    }
    $setup = $a.setup
    $instancePath = "$($setup.instance_path)"
    $percent = [math]::Min(100, [math]::Max(10, [int]$setup.resource_percent))

    SvmProgress 'GPU acceleration' 'Checking the host GPU' 2
    $hostGpu = $null
    foreach ($gpu in (SvmPartitionableGpus)) {
        if (-not $instancePath -or "$($gpu.Name)" -eq $instancePath) { $hostGpu = $gpu; break }
    }
    if (-not $hostGpu) { throw 'The selected GPU cannot be partitioned. Update its driver, or pick another GPU.' }

    # Drivers first: it is the step most likely to fail (no Windows on the
    # disk, BitLocker, ...), and failing here leaves the VM untouched.
    $driver = ''
    if ($setup.install_drivers) {
        $installed = SvmInstallGpuDrivers $vm "$($setup.pnp_device_id)"
        $driver = "$($installed.driver)"
    }

    SvmProgress 'GPU acceleration' 'Attaching the GPU partition' 96
    foreach ($existing in @(Get-VMGpuPartitionAdapter -VM $vm)) { Remove-VMGpuPartitionAdapter -VMGpuPartitionAdapter $existing }
    $supportsInstancePath = (Get-Command -Name Add-VMGpuPartitionAdapter).Parameters.ContainsKey('InstancePath')
    if ($instancePath -and $supportsInstancePath) {
        Add-VMGpuPartitionAdapter -VM $vm -InstancePath $instancePath
    } else {
        Add-VMGpuPartitionAdapter -VM $vm
    }

    # Share of each host resource the partition may use.
    $share = {
        param($max, $fallback)
        $value = [decimal]0
        if ($max) { $value = [decimal]$max }
        if ($value -le 0) { $value = [decimal]$fallback }
        return [uint64][math]::Floor($value * $percent / 100)
    }
    $vram = & $share $hostGpu.MaxPartitionVRAM 1000000000
    $encode = & $share $hostGpu.MaxPartitionEncode 18446744073709551615
    $decode = & $share $hostGpu.MaxPartitionDecode 1000000000
    $compute = & $share $hostGpu.MaxPartitionCompute 1000000000
    $adapter = @(Get-VMGpuPartitionAdapter -VM $vm) | Select-Object -First 1
    Set-VMGpuPartitionAdapter -VMGpuPartitionAdapter $adapter -MinPartitionVRAM $vram -MaxPartitionVRAM $vram -OptimalPartitionVRAM $vram
    Set-VMGpuPartitionAdapter -VMGpuPartitionAdapter $adapter -MinPartitionEncode $encode -MaxPartitionEncode $encode -OptimalPartitionEncode $encode
    Set-VMGpuPartitionAdapter -VMGpuPartitionAdapter $adapter -MinPartitionDecode $decode -MaxPartitionDecode $decode -OptimalPartitionDecode $decode
    Set-VMGpuPartitionAdapter -VMGpuPartitionAdapter $adapter -MinPartitionCompute $compute -MaxPartitionCompute $compute -OptimalPartitionCompute $compute

    SvmProgress 'GPU acceleration' 'Configuring the virtual machine' 98
    # GPU-P needs write-combined guest caches and room for the GPU's MMIO.
    Set-VM -VM $vm -GuestControlledCacheTypes $true -LowMemoryMappedIoSpace 1GB -HighMemoryMappedIoSpace 32GB
    # A partitioned GPU cannot be saved or checkpointed while in use.
    $changes = @()
    if ([bool]$vm.AutomaticCheckpointsEnabled) {
        Set-VM -VM $vm -AutomaticCheckpointsEnabled $false
        $changes += 'Automatic checkpoints were turned off.'
    }
    if ("$($vm.AutomaticStopAction)" -eq 'Save') {
        Set-VM -VM $vm -AutomaticStopAction ShutDown
        $changes += 'The automatic stop action was changed from Save to Shut down.'
    }

    return @{ changes = [string[]]$changes; driver = $driver }
}

function Svm-UpdateGpuDrivers {
    param($a)
    $vm = SvmVm $a
    $installed = SvmInstallGpuDrivers $vm "$($a.pnp_device_id)"
    return @{ driver = "$($installed.driver)" }
}

function Svm-DisableGpu {
    param($a)
    $vm = SvmVm $a
    SvmRequireOff $vm 'Disabling GPU acceleration'
    foreach ($existing in @(Get-VMGpuPartitionAdapter -VM $vm)) { Remove-VMGpuPartitionAdapter -VMGpuPartitionAdapter $existing }
    return $null
}

# ---------------------------------------------------------------------------
# Diagnostics (used by the test suite)

function Svm-Echo {
    param($a)
    if ($a.fail) { throw "$($a.fail)" }
    if ($a.steps) {
        for ($i = 1; $i -le [int]$a.steps; $i++) {
            SvmProgress 'Echo' "step $i" (100 * $i / [int]$a.steps)
            Start-Sleep -Milliseconds 200
        }
    }
    return [ordered]@{ text = "$($a.text)"; list = [string[]]@($a.list); nothing = $null; number = [uint64]$a.number; session = "$global:SvmSessionToken" }
}
