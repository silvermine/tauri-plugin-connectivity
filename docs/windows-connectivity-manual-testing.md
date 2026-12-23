# Windows Connectivity Manual Testing

Manual Windows scenarios for exercising
`crates/connectivity/src/platform/windows.rs`.

The Windows backend reads the preferred internet connection profile from WinRT
`NetworkInformation.GetInternetConnectionProfile()`. It reports connected when
the profile's connectivity level is `InternetAccess` or
`ConstrainedInternetAccess`, derives `metered` from the profile's
`NetworkCostType`, and derives `constrained` from the profile's data-limit,
roaming, and background data flags. The connection type comes from the
profile's WLAN and WWAN checks, then from the adapter's IANA interface type.

`captivePortal` is `true` when the connectivity level is
`ConstrainedInternetAccess`, and `false` otherwise, also when disconnected. The
examples leave it out except in the captive portal scenario.

`supportedConnectionTypes()` enumerates present hardware-backed adapters with
Win32 `GetAdaptersAddresses()` and `GetIfEntry2()`, so it can list transports
that are not connected.

Status changes come from `NetworkInformation.NetworkStatusChanged`. After each
notification, the plugin reads the status again and reports it only when it
differs from the last one reported.

## Reference Links

| Item | Link |
| ---- | ---- |
| Tauri Windows prerequisites | <https://v2.tauri.app/start/prerequisites/> |
| `NetworkInformation` API | <https://learn.microsoft.com/en-us/uwp/api/windows.networking.connectivity.networkinformation> |
| `NetworkStatusChanged` event | <https://learn.microsoft.com/en-us/uwp/api/windows.networking.connectivity.networkinformation.networkstatuschanged> |
| `ConnectionProfile` API | <https://learn.microsoft.com/en-us/uwp/api/windows.networking.connectivity.connectionprofile> |
| `ConnectionCost` API | <https://learn.microsoft.com/en-us/uwp/api/windows.networking.connectivity.connectioncost> |
| `GetAdaptersAddresses` API | <https://learn.microsoft.com/en-us/windows/win32/api/iphlpapi/nf-iphlpapi-getadaptersaddresses> |

## Scenario Coverage

| Scenario | Status | Expected result |
| -------- | ------ | --------------- |
| Wi-Fi connected | Not tested | `connected: true`, `connectionType: "wifi"` |
| Ethernet connected | Not tested | `connected: true`, `connectionType: "ethernet"` |
| Airplane mode | Not tested | disconnected |
| Metered connection | Not tested | `metered: true` |
| Data limit exceeded | Not tested | `constrained: true` |
| Captive portal | Not tested | `connected: true`, `constrained: false`, `captivePortal: true` |
| Supported transport classes | Not tested | present Wi-Fi, Ethernet, and WWAN adapters, without `unknown` |
| Connection status changes | Not tested | one `Status Changes` entry per real change, none for repeats |

## Base Test Setup

Install the Windows prerequisites from the Tauri prerequisites page (Microsoft
C++ Build Tools and WebView2), Rust, and Node.js. Then install the root and
example dependencies and run the automated checks:

```powershell
npm install
npm test
cd examples/tauri-app
npm install
```

Run the desktop example app:

```powershell
cd examples/tauri-app
npm run dev
```

For each scenario, press `Refresh` in the example app and record the
`Raw response`.

## Useful Observation Commands

Run these commands in PowerShell before and after changing network state:

```powershell
Get-NetConnectionProfile
Get-NetAdapter | Format-Table Name, InterfaceDescription, Status, MediaType
Get-NetAdapter -Physical | Format-Table Name, InterfaceDescription, Status, MediaType
Get-NetRoute -DestinationPrefix 0.0.0.0/0
netsh wlan show interfaces
```

To see the same profile values the plugin reads, use Windows PowerShell 5.1,
which can load WinRT types (PowerShell 7 cannot):

```powershell
$info = [Windows.Networking.Connectivity.NetworkInformation, Windows.Networking.Connectivity, ContentType = WindowsRuntime]
$connectionProfile = $info::GetInternetConnectionProfile()
$connectionProfile.GetNetworkConnectivityLevel()
$connectionProfile.GetConnectionCost()
```

No profile means the plugin reports disconnected.

## Manual Scenarios

The Settings paths below are from Windows 11; Windows 10 uses similar pages
under `Settings > Network & Internet`.

### Wi-Fi Connected

1. Disconnect Ethernet.
2. Connect to a Wi-Fi network.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "metered": false,
   "constrained": false,
   "connectionType": "wifi"
}
```

### Ethernet Connected

1. Connect Ethernet.
2. Turn Wi-Fi off.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "metered": false,
   "constrained": false,
   "connectionType": "ethernet"
}
```

### Airplane Mode

1. Disconnect Ethernet.
2. Enable airplane mode, and make sure Wi-Fi is off.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": false,
   "metered": false,
   "constrained": false,
   "connectionType": "unknown"
}
```

### Metered Connection

1. Open `Settings > Network & internet > Wi-Fi > <network> properties`, or
   `Settings > Network & internet > Ethernet` for a wired connection.
2. Turn `Metered connection` on.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "metered": true
}
```

Turn `Metered connection` off after the test. When Windows reports the cost as
unknown, `metered` is `null`.

### Data Limit Exceeded

1. Open `Settings > Network & internet > Advanced network settings > Data usage`.
2. Set a data limit for the active network that is lower than the data already
   used.
3. Run or refresh the example app.

Expected response:

```json
{
   "connected": true,
   "constrained": true
}
```

Remove the data limit after the test.

### Captive Portal

1. Connect to a Wi-Fi network with a captive portal.
2. Do not complete the captive portal sign-in.
3. Run or refresh the example app.

If Windows reports `ConstrainedInternetAccess`, the expected response is:

```json
{
   "connected": true,
   "constrained": false,
   "captivePortal": true,
   "connectionType": "wifi"
}
```

### Supported Connection Types

1. Run `Get-NetAdapter -Physical` and note the Wi-Fi, Ethernet, and mobile
   broadband adapters.
2. Run or refresh the example app.

`supportedConnectionTypes()` should list each of those transport classes once,
ordered as Wi-Fi, Ethernet, Cellular, without `"unknown"`, whether or not the
adapter is connected. For example, on a laptop with Wi-Fi and Ethernet:

```json
["wifi", "ethernet"]
```

Virtual adapters, such as VPN, Hyper-V, or VirtualBox adapters, should not add
a transport class.

### Connection Status Changes

The example app calls `onConnectionStatusChanged()` when it starts and lists
each status it receives under `Status Changes`, newest first. The status panel
shows each of these statuses as it arrives, and what `Refresh` reads until the
next one arrives; the line under its heading says which of the two it shows. The
first entry is the status at startup. Each later entry must differ from the entry
before it in at least one field.

Each `NetworkStatusChanged` notification makes the plugin read the status again,
and only a changed status adds an entry. Pressing `Refresh` never adds one.

1. Connect to Wi-Fi with Ethernet disconnected, then start the example app.

   Expected: one entry, `connected: true, type: wifi`.

2. Press `Refresh` several times.

   Expected: no new entry.

3. Enable airplane mode, and make sure Wi-Fi is off.

   Expected: one new entry, `connected: false, type: unknown`, without pressing
   `Refresh`.

4. Disable airplane mode. Turn Wi-Fi back on if it stays off.

   Expected: one new entry, `connected: true, type: wifi`, once Windows
   reconnects.

5. Turn `Metered connection` on for the Wi-Fi network, then off.

   Expected: one entry with `metered: true`, then one with `metered: false`.

6. Connect Ethernet while Wi-Fi stays connected.

   Expected: a new entry with `type: ethernet` if Windows makes Ethernet the
   preferred internet profile; otherwise, no entry.

7. Disable and re-enable an adapter that does not carry the internet profile,
   for example a VirtualBox host-only adapter, in an elevated PowerShell:

   ```powershell
   Disable-NetAdapter -Name "<adapter name>" -Confirm:$false
   Enable-NetAdapter -Name "<adapter name>"
   ```

   Windows raises `NetworkStatusChanged` for this, but the status does not
   change. Expected: no new entry.

8. Reload the page: right-click it, choose `Inspect`, and run
   `location.reload()` in the console of the developer tools. Then repeat
   steps 3 and 4.

   Expected: `Status Changes` starts again with one entry, the current status,
   and steps 3 and 4 add their entries once each, as before the reload.

9. Press `Stop watching`, then repeat step 3. Press `Watch`, then repeat
   step 4.

   Expected: step 3 adds no entry. Pressing `Watch` adds one entry with the
   current status, the same as step 3's entry, and step 4 adds its entry as
   before.

A transition can pass through an intermediate state, for example disconnected,
or `captivePortal: true` while Windows checks internet access on a new network.
Each such state is its own entry. If an entry repeats the one before it, or a
real change produces no entry after a few seconds, record the steps and the
`Status Changes` log.
