# Linux Connectivity Manual Testing

Manual Linux scenarios for exercising `src/platform/linux.rs`.

The Linux implementation has two runtime paths:

   * NetworkManager over system D-Bus. This is the preferred path when
     `org.freedesktop.NetworkManager` owns its bus name. For cellular devices,
     this path may also query ModemManager for roaming state.
   * Passive fallback using `/proc/net/route`, `/proc/net/ipv6_route`, and
     `/sys/class/net`. This path is used when the system bus is unavailable,
     NetworkManager is not running, or a NetworkManager query fails.

`captivePortal` is `true` only when NetworkManager reports `portal`. It is
`null` when NetworkManager connectivity is `unknown`, when NetworkManager's
connectivity check is disabled, and on the passive fallback, and `false`
otherwise. The examples leave it out except in the captive portal scenario.

## Reference Links

| Item | Link |
| ---- | ---- |
| Tauri Linux prerequisites | <https://v2.tauri.app/start/prerequisites/> |
| VirtualBox networking manual | <https://www.virtualbox.org/manual/ch06.html> |
| NetworkManager `nmcli` manual | <https://networkmanager.pages.freedesktop.org/NetworkManager/NetworkManager/nmcli.html> |
| NetworkManager config manual | <https://networkmanager.pages.freedesktop.org/NetworkManager/NetworkManager/NetworkManager.conf.html> |
| NetworkManager D-Bus types | <https://networkmanager.pages.freedesktop.org/NetworkManager/NetworkManager/nm-dbus-types.html> |
| ModemManager 3GPP D-Bus interface | <https://www.freedesktop.org/software/ModemManager/api/latest/gdbus-org.freedesktop.ModemManager1.Modem.Modem3gpp.html> |
| WebKitGTK environment variables | <https://trac.webkit.org/wiki/EnvironmentVariables> |

## Scenario Coverage

The Status column shows which scenarios were tested manually.

| Scenario | Environment | Status | Expected result |
| -------- | ----------- | ------ | --------------- |
| Passive fallback connected | WSL2 or VM without NetworkManager | Tested | `connected: true`, `ethernet` |
| Passive fallback disconnected | WSL2 or VM without default route | Tested | disconnected |
| NetworkManager full connectivity | VirtualBox NAT or bridged adapter | Tested | `connected: true`, `ethernet` |
| NetworkManager metered | VirtualBox NAT or bridged adapter | Tested | `metered: true`, `constrained: true` |
| NetworkManager disabled | VirtualBox VM | Tested | disconnected |
| Virtual cable disconnected | VirtualBox VM | Tested | disconnected |
| Local-only `none` | VirtualBox host-only adapter | Tested | disconnected |
| NetworkManager limited | VirtualBox host-only adapter | Tested | `connected: true`, `constrained: true` |
| Captive portal | NetworkManager fake portal check | Not tested with `captivePortal` | `connected: true`, `constrained: false`, `captivePortal: true` |
| Connectivity check disabled | NetworkManager config override | Not tested with `captivePortal` | `connected: true`, `captivePortal: null` |
| Wi-Fi unmetered and metered | Physical Wi-Fi or USB Wi-Fi pass-through | Tested | `connectionType: "wifi"` |
| Unknown transport | VM or uncommon primary interface | Tested | `connectionType: "unknown"` |
| Cellular modem | ModemManager and WWAN hardware | Not tested | `connectionType: "cellular"` |
| Cellular roaming | ModemManager and roaming SIM/network | Not tested | `constrained: true` |

VirtualBox NAT, bridged, host-only, and internal networks normally appear in the
guest as Ethernet. Use physical hardware or USB pass-through for Wi-Fi and WWAN
transport tests.

On Linux, `metered: true` always implies `constrained: true` because constrained
is derived as:

```text
constrained = network_manager_connectivity_is_limited
   || network_manager_device_is_metered
   || modem_manager_reports_roaming
```

A NetworkManager `portal` state sets `captivePortal: true` and does not set
`constrained`.

The passive fallback reports `metered: None` and `constrained: None` to Rust
callers, and `null` for both fields to JavaScript callers, because kernel route
tables do not expose either policy signal. Other unknown NetworkManager and
ModemManager signals are reported as `None` in Rust and `null` in JavaScript.

A confirmed `true` wins, a safe result requires every relevant signal to be
known false, and any remaining uncertainty produces `None` in Rust or `null` in
JavaScript.

## Base Test Setup

Use one checkout of this repository in each Linux environment.

```sh
git clone https://github.com/silvermine/tauri-plugin-connectivity.git
cd tauri-plugin-connectivity
npm install
npm run build
```

Install the Linux system packages from the official Tauri prerequisites page for
the distribution under test. For Ubuntu or Debian based guests:

```sh
sudo apt update
sudo apt install -y \
   build-essential \
   curl \
   file \
   libayatana-appindicator3-dev \
   librsvg2-dev \
   libssl-dev \
   libwebkit2gtk-4.1-dev \
   libxdo-dev \
   network-manager \
   pkg-config \
   wget
```

Install Rust if the VM does not already have the toolchain:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
rustup show
```

Run the automated checks once before starting manual scenario work:

```sh
npm test
```

Run the example app:

```sh
cd examples/tauri-app
npm install
npm run dev
```

### Lubuntu Blank Window Workaround

If the Tauri window opens but the page is blank on Lubuntu, set
`WEBKIT_DISABLE_COMPOSITING_MODE=1`. Tauri uses WebKitGTK on Linux, and this
forces WebKitGTK to disable accelerated compositing for that process.

Test it for the current shell first:

```sh
cd examples/tauri-app
WEBKIT_DISABLE_COMPOSITING_MODE=1 npm run dev
```

If that fixes the blank page, add it globally on the test machine:

```sh
echo WEBKIT_DISABLE_COMPOSITING_MODE=1 | sudo tee -a /etc/environment
```

Then log out and back in, or reboot, and verify:

```sh
printenv WEBKIT_DISABLE_COMPOSITING_MODE
```

Use the global setting only for the Linux test environment. If another WebKitGTK
rendering issue still produces a blank page, also try this one-command variant:

```sh
WEBKIT_DISABLE_DMABUF_RENDERER=1 npm run dev
```

For each manual scenario, press `Refresh status` in the example app and record
the `Raw response`.

The plugin reads NetworkManager's cached `Connectivity` property. Run
`nmcli networking connectivity check` before refreshing the app when the scenario
changes connectivity.

## Useful Observation Commands

Run these commands before and after changing network state.

```sh
nmcli general status
nmcli networking connectivity
nmcli connection show --active
ip route
cat /proc/net/route
cat /proc/net/ipv6_route
ls -l /sys/class/net
```

For the active NetworkManager profile and device:

```sh
ACTIVE="$(nmcli -t -f NAME,DEVICE connection show --active | \
   awk -F: '$2 != "lo" { print; exit }')"
PROFILE="${ACTIVE%%:*}"
IFACE="${ACTIVE##*:}"
DEVICE_PATH="$(nmcli -g GENERAL.DBUS-PATH device show "$IFACE")"

printf 'profile=%s\niface=%s\ndevice_path=%s\n' \
   "$PROFILE" "$IFACE" "$DEVICE_PATH"

nmcli -f GENERAL.DEVICE,GENERAL.TYPE,GENERAL.STATE,GENERAL.CONNECTION \
   device show "$IFACE"

nmcli -g connection.metered connection show "$PROFILE"

busctl get-property \
   org.freedesktop.NetworkManager \
   /org/freedesktop/NetworkManager \
   org.freedesktop.NetworkManager \
   Connectivity

busctl get-property \
   org.freedesktop.NetworkManager \
   /org/freedesktop/NetworkManager \
   org.freedesktop.NetworkManager \
   State

busctl get-property \
   org.freedesktop.NetworkManager \
   "$DEVICE_PATH" \
   org.freedesktop.NetworkManager.Device \
   DeviceType

busctl get-property \
   org.freedesktop.NetworkManager \
   "$DEVICE_PATH" \
   org.freedesktop.NetworkManager.Device \
   Metered
```

Important enum values used by the plugin:

| Source | Value | Meaning in plugin |
| ------ | ----- | ----------------- |
| NetworkManager `Connectivity` | `4` | Connected |
| NetworkManager `Connectivity` | `2` | Connected, `captivePortal: true` |
| NetworkManager `Connectivity` | `3` | Connected and constrained |
| NetworkManager `Connectivity` | `1` | Disconnected |
| NetworkManager `Connectivity` | `0` | Fall back to `State` |
| NetworkManager `State` | `70` | Connected if connectivity is unknown |
| NetworkManager `DeviceType` | `1` | Ethernet |
| NetworkManager `DeviceType` | `2` | Wi-Fi |
| NetworkManager `DeviceType` | `8` | Cellular modem |
| NetworkManager `Metered` | `1`, `3` | Metered |
| NetworkManager `Metered` | `2`, `4` | Not metered |
| NetworkManager `Metered` | `0` | Unknown: `None` in Rust; `null` in JavaScript |
| ModemManager `RegistrationState` | `5`, `7`, `10` | Roaming in Rust and JavaScript; `constrained: true` |
| ModemManager `RegistrationState` | `4` | Unknown |

JavaScript previously reported `constrained: false` for registration states
`7` and `10`. Treating these documented roaming states as constrained is an
intentional correction.

## Supported Connection Types

The `supportedConnectionTypes()` API reports physical transport classes present
on the device, not just the active/default route. The Linux backend first reads
NetworkManager's realized `Devices` list. If NetworkManager is unavailable, it
falls back to `/sys/class/net` and filters virtual interfaces.

### NetworkManager Terminal Check

List the realized devices and their NetworkManager `DeviceType` values:

```sh
nmcli -t -f DEVICE,TYPE,STATE device status

for DEVICE in $(nmcli -t -f DEVICE device status | grep -v '^lo$'); do
   DEVICE_PATH="$(nmcli -g GENERAL.DBUS-PATH device show "$DEVICE")"
   DEVICE_TYPE="$(busctl get-property \
      org.freedesktop.NetworkManager \
      "$DEVICE_PATH" \
      org.freedesktop.NetworkManager.Device \
      DeviceType)"

   printf '%s %s %s\n' "$DEVICE" "$DEVICE_PATH" "$DEVICE_TYPE"
done
```

Expected mapping:

| Terminal value | Expected API item |
| -------------- | ----------------- |
| `u 1` | `"ethernet"` |
| `u 2` | `"wifi"` |
| `u 8` | `"cellular"` |

The API response is deduplicated and ordered as Wi-Fi, Ethernet, Cellular.

Example on a laptop with Wi-Fi and Ethernet hardware:

```json
["wifi", "ethernet"]
```

Example on a VM with only a virtualized Ethernet adapter:

```json
["ethernet"]
```

Loopback, VPN, bridge, tunnel, and other unknown/virtual device types should not
appear in the result.

### Sysfs Fallback Terminal Check

To inspect what the fallback can see without NetworkManager:

```sh
for IFACE_PATH in /sys/class/net/*; do
   IFACE="$(basename "$IFACE_PATH")"

   if [ "$IFACE" = "lo" ] || readlink -f "$IFACE_PATH" | grep -q '/virtual/'; then
      continue
   fi

   printf '%s type=%s wifi_marker=%s wwan_marker=%s\n' \
      "$IFACE" \
      "$(cat "$IFACE_PATH/type" 2>/dev/null || true)" \
      "$(test -d "$IFACE_PATH/wireless" \
         || test -d "$IFACE_PATH/phy80211" \
         || test -d "$IFACE_PATH/ieee80211" \
         || test -d "$IFACE_PATH/device/ieee80211"; echo $?)" \
      "$(test -d "$IFACE_PATH/wwan" \
         || test -d "$IFACE_PATH/device/wwan"; echo $?)"
done
```

Expected fallback mapping:

   * Wi-Fi marker exit code `0` means `"wifi"`.
   * WWAN marker exit code `0` means `"cellular"`.
   * `type=1` with no Wi-Fi or WWAN marker means `"ethernet"`.

### End-To-End Example App Check

Run the example app and press the **Refresh** button.
The app should show the same deduplicated classes predicted by the terminal
commands above.

```sh
cd examples/tauri-app
npm run dev
```

Expected raw response examples:

```json
{
   "status": {
      "connected": true,
      "metered": false,
      "constrained": false,
      "connectionType": "wifi"
   },
   "supportedConnectionTypes": ["wifi", "ethernet"]
}
```

```json
{
   "status": {
      "connected": true,
      "metered": false,
      "constrained": false,
      "connectionType": "ethernet"
   },
   "supportedConnectionTypes": ["ethernet"]
}
```

## WSL2 Fallback Scenarios

Install Ubuntu or another WSL distribution:

```powershell
wsl --install -d Ubuntu
wsl --set-version Ubuntu 2
```

Inside WSL2, verify the fallback path:

```sh
systemctl is-active NetworkManager || true
busctl --system list | grep NetworkManager || true
ip route
cat /proc/net/route
cat /proc/net/ipv6_route
```

Expected connected fallback response when a non-loopback IPv4 or IPv6 default
route exists:

```json
{
   "connected": true,
   "metered": null,
   "constrained": null,
   "connectionType": "ethernet"
}
```

To test fallback disconnected, delete the default route temporarily:

```sh
DEFAULT_ROUTE="$(ip route show default | head -n 1)"
sudo ip route del default
ip route
```

Expected response:

```json
{
   "connected": false,
   "metered": false,
   "constrained": false,
   "connectionType": "unknown"
}
```

Restore the WSL network by restarting the distribution from PowerShell:

```powershell
wsl --shutdown
wsl -d Ubuntu
```

## VirtualBox VM Setups

Use snapshots before changing network state.

Create at least two VMs:

| VM | Suggested distro | Purpose |
| -- | ---------------- | ------- |
| `nm-vm` | Ubuntu Desktop or Fedora Workstation | NetworkManager D-Bus branch |
| `fallback-vm` | Ubuntu Server, Debian, or Ubuntu Desktop | Passive fallback branch |
| `hardware-vm` | Ubuntu Desktop or Fedora Workstation | USB Wi-Fi or USB modem tests |

Start `nm-vm` with a single VirtualBox network adapter:

| VirtualBox adapter mode | Useful coverage |
| ----------------------- | --------------- |
| NAT | Connected Ethernet with internet |
| Bridged Adapter | Connected Ethernet with LAN behavior closer to hardware |
| Host-only Adapter | Local network without internet |
| Internal Network | Isolated guest network |
| Cable connected unchecked | Disconnected |

The plugin sees the virtual NIC as Ethernet for all of these modes.

## NetworkManager Ethernet Scenarios

Use `nm-vm` with a NAT or bridged adapter. Confirm NetworkManager owns the bus:

```sh
busctl --system list | grep org.freedesktop.NetworkManager
nmcli networking on
nmcli networking connectivity check
```

### Ethernet Unmetered

```sh
ACTIVE="$(nmcli -t -f NAME,DEVICE connection show --active | \
   awk -F: '$2 != "lo" { print; exit }')"
PROFILE="${ACTIVE%%:*}"
IFACE="${ACTIVE##*:}"

sudo nmcli connection modify "$PROFILE" connection.metered no
sudo nmcli connection down "$PROFILE"
sudo nmcli connection up "$PROFILE"
nmcli networking connectivity check
```

Expected response:

```json
{
   "connected": true,
   "metered": false,
   "constrained": false,
   "connectionType": "ethernet"
}
```

### Ethernet Metered

```sh
sudo nmcli connection modify "$PROFILE" connection.metered yes
sudo nmcli connection down "$PROFILE"
sudo nmcli connection up "$PROFILE"
nmcli networking connectivity check
```

Expected response:

```json
{
   "connected": true,
   "metered": true,
   "constrained": true,
   "connectionType": "ethernet"
}
```

Reset after the test:

```sh
sudo nmcli connection modify "$PROFILE" connection.metered no
sudo nmcli connection down "$PROFILE"
sudo nmcli connection up "$PROFILE"
```

### Ethernet Unknown Or Guessed Metered

NetworkManager can guess a device's runtime metered state when the profile is
`unknown`. The plugin treats NetworkManager `Metered` value `3` as metered.

```sh
sudo nmcli connection modify "$PROFILE" connection.metered unknown
sudo nmcli connection down "$PROFILE"
sudo nmcli connection up "$PROFILE"
```

Verify the runtime property:

```sh
DEVICE_PATH="$(nmcli -g GENERAL.DBUS-PATH device show "$IFACE")"
busctl get-property \
   org.freedesktop.NetworkManager \
   "$DEVICE_PATH" \
   org.freedesktop.NetworkManager.Device \
   Metered
```

If the value is `u 3`, expect the metered response. If the value is `u 4` or
`u 2`, expect the unmetered response. If NetworkManager still reports `u 0`,
Rust callers receive `None` and JavaScript callers receive `null`.

## NetworkManager Disconnected Scenarios

### Networking Off

```sh
sudo nmcli networking off
nmcli networking connectivity
```

Expected response:

```json
{
   "connected": false,
   "metered": false,
   "constrained": false,
   "connectionType": "unknown"
}
```

Restore:

```sh
sudo nmcli networking on
sudo nmcli connection up "$PROFILE"
nmcli networking connectivity check
```

### Virtual Cable Disconnected

In VirtualBox, open the VM network settings and uncheck `Cable connected`.
Refresh the app.

Expected response:

```json
{
   "connected": false,
   "metered": false,
   "constrained": false,
   "connectionType": "unknown"
}
```

Reconnect the cable and run:

```sh
sudo nmcli connection up "$PROFILE"
nmcli networking connectivity check
```

### Limited, Local-Only, Or Captive Connectivity

Use a Host-only Adapter for local-only VirtualBox networking.

1. Shut down the VM.
2. In VirtualBox, open `Tools` > `Network Manager` > `Host-only Networks`.
3. Create a host-only network if one does not already exist. The default name is
   usually `vboxnet0`.
4. Keep DHCP enabled for the host-only network.
5. Open the VM settings.
6. Go to `Network` > `Adapter 1`.
7. Set `Attached to` to `Host-only Adapter`.
8. Set `Name` to the host-only network, for example `vboxnet0`.
9. Keep `Cable connected` checked.
10. Start the VM.

After the VM boots, reconnect NetworkManager and capture the active profile:

```sh
sudo nmcli networking on

ACTIVE="$(nmcli -t -f NAME,DEVICE connection show --active | \
   awk -F: '$2 != "lo" { print; exit }')"
PROFILE="${ACTIVE%%:*}"
IFACE="${ACTIVE##*:}"

sudo nmcli connection up "$PROFILE"
```

Verify that the guest has local network access but not internet access:

```sh
ip addr show "$IFACE"
ip route
ping -c 1 192.168.56.1 || true
ping -c 1 1.1.1.1 || true
```

The host-only network commonly uses `192.168.56.1` for the host side. Use the
address shown by VirtualBox if it differs.

Then refresh NetworkManager's cached connectivity state:

```sh
nmcli networking connectivity check
nmcli networking connectivity
```

If NetworkManager reports `none`, the plugin should return disconnected:

```json
{
   "connected": false,
   "metered": false,
   "constrained": false,
   "connectionType": "unknown"
}
```

If NetworkManager reports `limited`, the plugin should return connected and
constrained:

```json
{
   "connected": true,
   "metered": false,
   "constrained": true,
   "connectionType": "ethernet"
}
```

To cover captive portal behavior, use a real captive portal network or configure
a temporary NetworkManager connectivity check in a test VM. NetworkManager
reports `portal` when its check URI is reachable, but the response does not
match the configured online response.

Create a fake portal check:

```sh
sudo tee /etc/NetworkManager/conf.d/99-connectivity-portal-test.conf >/dev/null <<'EOF'
[connectivity]
enabled=true
uri=http://example.com/
response=NetworkManager is online
interval=5
EOF

sudo systemctl restart NetworkManager
```

Force a connectivity check:

```sh
nmcli networking connectivity check
nmcli networking connectivity
```

Expected `nmcli` output:

```text
portal
```

Confirm the D-Bus value read by the plugin:

```sh
busctl get-property \
   org.freedesktop.NetworkManager \
   /org/freedesktop/NetworkManager \
   org.freedesktop.NetworkManager \
   Connectivity
```

Expected D-Bus output:

```text
u 2
```

Run the example app and refresh the status:

```sh
cd examples/tauri-app
WEBKIT_DISABLE_COMPOSITING_MODE=1 npm run dev
```

If NetworkManager reports `portal`, the plugin should return connected, with
`captivePortal: true` and `constrained: false`:

```json
{
   "connected": true,
   "metered": false,
   "constrained": false,
   "captivePortal": true,
   "connectionType": "ethernet"
}
```

The `connectionType` may be `wifi` when testing on a real Wi-Fi captive portal.

Remove the temporary portal check when the scenario is complete:

```sh
sudo rm /etc/NetworkManager/conf.d/99-connectivity-portal-test.conf
sudo systemctl restart NetworkManager
nmcli networking connectivity check
```

Restore the VM's normal internet path by shutting it down and changing
`Adapter 1` back to `NAT` or `Bridged Adapter`.

## NetworkManager Connectivity Check Disabled

This scenario covers a disabled NetworkManager connectivity check.
NetworkManager then reports `Connectivity` as `FULL` with a default route, or
`LIMITED` without one, not `unknown`. The D-Bus mock tests cover the `unknown`
fallback to `State`.

Create a temporary NetworkManager config:

```sh
sudo mkdir -p /etc/NetworkManager/conf.d
printf '%s\n' \
   '[connectivity]' \
   'enabled=false' \
   | sudo tee /etc/NetworkManager/conf.d/99-connectivity-test.conf

sudo systemctl restart NetworkManager
```

Check the D-Bus values:

```sh
busctl get-property \
   org.freedesktop.NetworkManager \
   /org/freedesktop/NetworkManager \
   org.freedesktop.NetworkManager \
   Connectivity

busctl get-property \
   org.freedesktop.NetworkManager \
   /org/freedesktop/NetworkManager \
   org.freedesktop.NetworkManager \
   ConnectivityCheckEnabled
```

If `Connectivity` is `u 4` or `u 3` and `ConnectivityCheckEnabled` is
`b false`, expected response is connected with `captivePortal: null`.

Remove the temporary config after the scenario:

```sh
sudo rm /etc/NetworkManager/conf.d/99-connectivity-test.conf
sudo systemctl restart NetworkManager
nmcli networking connectivity check
```

## Passive Fallback In A VM

Use `fallback-vm`. The simplest way to force fallback is to stop
NetworkManager while keeping the current interface and route in place.

```sh
systemctl is-active NetworkManager || true
ip route

sudo systemctl stop NetworkManager
busctl --system list | grep org.freedesktop.NetworkManager || true
ip route
```

If the default route is still present, expected response is:

```json
{
   "connected": true,
   "metered": null,
   "constrained": null,
   "connectionType": "ethernet"
}
```

If stopping NetworkManager removes the route, re-add a temporary route inside
the VM. Replace the interface and gateway with values from `ip route` before the
service was stopped.

```sh
sudo ip link set "$IFACE" up
sudo ip route add default via "$GATEWAY" dev "$IFACE"
```

To cover fallback disconnected:

```sh
sudo ip route del default
```

Expected response:

```json
{
   "connected": false,
   "metered": false,
   "constrained": false,
   "connectionType": "unknown"
}
```

Restore:

```sh
sudo systemctl start NetworkManager
sudo nmcli networking on
sudo nmcli connection up "$PROFILE"
```

## Wi-Fi Scenarios

Use a physical Linux machine with Wi-Fi or pass a USB Wi-Fi adapter through to a
VirtualBox VM.

Install Wi-Fi tooling if needed:

```sh
sudo apt install -y network-manager iw wireless-tools
```

Connect using NetworkManager:

```sh
nmcli device wifi list
sudo nmcli device wifi connect "$SSID" password "$PASSWORD"
nmcli connection show --active
```

Set the Wi-Fi profile to unmetered:

```sh
ACTIVE="$(nmcli -t -f NAME,DEVICE connection show --active | \
   awk -F: '$2 != "lo" { print; exit }')"
PROFILE="${ACTIVE%%:*}"

sudo nmcli connection modify "$PROFILE" connection.metered no
sudo nmcli connection down "$PROFILE"
sudo nmcli connection up "$PROFILE"
nmcli networking connectivity check
```

Expected unmetered response:

```json
{
   "connected": true,
   "metered": false,
   "constrained": false,
   "connectionType": "wifi"
}
```

Set the Wi-Fi profile to metered:

```sh
sudo nmcli connection modify "$PROFILE" connection.metered yes
sudo nmcli connection down "$PROFILE"
sudo nmcli connection up "$PROFILE"
nmcli networking connectivity check
```

Expected metered response:

```json
{
   "connected": true,
   "metered": true,
   "constrained": true,
   "connectionType": "wifi"
}
```

To test Wi-Fi fallback classification, stop NetworkManager after the Wi-Fi
connection is active and make sure the default route remains. The passive
fallback checks `/sys/class/net/$IFACE/wireless` or an `80211` marker.

## Cellular And ModemManager Scenarios

These scenarios were not manually tested in this pass.

Use a physical Linux machine with a WWAN modem or pass a USB modem through to a
VirtualBox VM. Install ModemManager and enable WWAN:

```sh
sudo apt install -y modemmanager network-manager usbutils
sudo systemctl enable --now ModemManager NetworkManager
sudo nmcli radio wwan on
mmcli -L
```

Create a GSM profile. Replace `$APN` and add username, password, or SIM PIN
settings if the carrier requires them.

```sh
sudo nmcli connection add \
   type gsm \
   ifname "*" \
   con-name test-cellular \
   apn "$APN"

sudo nmcli connection up test-cellular
nmcli connection show --active
```

Expected unmetered, non-roaming response when the profile is not metered:

```sh
sudo nmcli connection modify test-cellular connection.metered no
sudo nmcli connection down test-cellular
sudo nmcli connection up test-cellular
```

```json
{
   "connected": true,
   "metered": false,
   "constrained": false,
   "connectionType": "cellular"
}
```

Expected metered response:

```sh
sudo nmcli connection modify test-cellular connection.metered yes
sudo nmcli connection down test-cellular
sudo nmcli connection up test-cellular
```

```json
{
   "connected": true,
   "metered": true,
   "constrained": true,
   "connectionType": "cellular"
}
```

To cover the ModemManager roaming branch, the modem must expose a roaming 3GPP
registration state.

Find the modem object path:

```sh
mmcli -L
```

Then verify the registration state:

```sh
busctl get-property \
   org.freedesktop.ModemManager1 \
   /org/freedesktop/ModemManager1/Modem/0 \
   org.freedesktop.ModemManager1.Modem.Modem3gpp \
   RegistrationState
```

When that value is `u 5`, expected response with `connection.metered no` is:

```json
{
   "connected": true,
   "metered": false,
   "constrained": true,
   "connectionType": "cellular"
}
```

## Unknown Connection Type Scenarios

Unknown type can happen when NetworkManager reports an unsupported device type,
when no primary connection is available, or when the passive fallback finds a
default route but no Wi-Fi, WWAN, or Ethernet marker in sysfs.

Practical options:

   * Connect through a VPN, tunnel, or uncommon virtual device and make it the
     primary route.
   * Use an isolated test VM with a custom interface managed outside
     NetworkManager.
   * Record any real environment where the observation commands show a default
     route but the plugin returns `connectionType: "unknown"`.

With NetworkManager and readable policy signals, the expected connected unknown
transport response is:

```json
{
   "connected": true,
   "metered": false,
   "constrained": false,
   "connectionType": "unknown"
}
```

When no primary connection details are available, or when this comes from the
passive fallback, the policy fields are unknown:

```json
{
   "connected": true,
   "metered": null,
   "constrained": null,
   "connectionType": "unknown"
}
```

If NetworkManager is active and the unknown device is metered, then constrained
should also be true:

```json
{
   "connected": true,
   "metered": true,
   "constrained": true,
   "connectionType": "unknown"
}
```
