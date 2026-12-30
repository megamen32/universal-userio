# userio-phone `mcp` crash loop: phone tunnel refused (29.12.2026)

## Symptom

`userio/userio-phone` container `mcp` (`ssh -N -L <IP address>:18080:<IP address>:8080 -p 22220 <SSH user>@<IP address>`)
had 131–143 restarts in 4 days and logged `Connection closed by <IP address> port 22220`, exit code 255.
`link` and `sms` stayed ready.

## Path

pod `link` (`phone_link.py`) on <IP address>:22220 tries two upstreams:

1. `<IP address>:8022`, the phone's Termux sshd on the home LAN: **timed out**.
2. `userio-host100:22220` → `/run/userio-host/phone.sock` → `userio-host-phone.service`
   (`systemd-socket-proxyd <IP address>:22220` on server-100): **TCP accepted, then closed without a banner**.
   Journal: `Failed to connect to remote host: Connection refused` about 70 times an hour.
   `ss -ltn` on server-100 had no 22220/22221 listener.

When neither upstream sends an ssh banner, `link` closes the socket, `ssh` in `mcp` exits 255, and k3s restarts it.
So **`mcp` dies every time the phone's own reverse SSH to server-100 is gone**. Its restart count is a counter of tunnel outages.

## Cause

The S21 keeps the reverse tunnel itself: `~/.termux/boot/10-phone-dev-tunnel.sh` (source:
`ServersAdministartion/infra/android-s21/10-phone-dev-tunnel.sh`) runs `autossh -R 22220:8022 -R 22221:5555 -R 3130:3126
-p 22104 <SSH user>@<IP address>` as the Termux user (uid 10327).

Evidence gathered over the phone's LAN ADB (<IP address>:5555) under S21 lease:

- `settings get secure always_on_vpn_app` → `com.bezrabotnyi.mobile` (BezVPN).
- `dumpsys connectivity trafficcontroller` → `sUidOwnerMap: 10327 HAPPY_BOX_MATCH IIF_MATCH BACKGROUND_MATCH 48`.
  IIF_MATCH 48 means incoming packets for Termux are accepted only on tun0, which Android does for apps under a non-bypassable VPN.
- `ip route get <IP address> uid 10327` → `dev wlan0 table wlan0`: the policy rule 8000 from the script still sends the SYN around the VPN.
- As Termux: `ssh -v -p 22104 <SSH user>@<IP address>` → `connect ... Connection timed out`: the SYN-ACK arrives on wlan0 and is dropped.
- As root on the same phone: `nc <IP address> 22104` → `SSH-2.0-OpenSSH_8.9p1 Ubuntu-3`. Root has no UID binding.
- The same IIF_MATCH drop explains why the LAN upstream `<IP address>:8022` times out while ping and adbd (system UID) answer.

The `ip rule` bypass in the script was written for the earlier v2ray VPN, which was bypassable and only routed traffic.
BezVPN, the permanent VPN since 29.12, also filters by UID, so the bypass stopped working. Since then the tunnel was down for good:
after server-100 rebooted at 10:38 the proxy was refused every minute and the ADB heartbeat stayed at `adb_state=missing` all day.

The **older restarts (25–28.12)** come from the same coupling, not from BezVPN: every drop of the phone tunnel (mobile/Wi-Fi
handover, autossh reconnect, server-100 reboot) kills `mcp` immediately, because its only job is one `ssh -N` through that tunnel.
`server-100` auth.log shows the phone key reconnecting (`<key fingerprint>`) and one
`bind [<IP address>]:22220: Address already in use` (18:09:26), i.e. a reconnect racing a half-dead previous session.
Today BezVPN turned these short outages into a permanent one.

## Fix (done 29.12, 20:24 MSK)

- ServersAdministartion PR #178: the ingress tunnel starts through `su -c` (root, outside the VPN UID filter), and the
  liveness and stale checks read `/proc` through su (Termux cannot see root processes). Forwarded ports still reach
  Termux sshd and adbd over loopback, which IIF_MATCH allows. BezVPN stays on; no keys changed.
- Deployed to the phone (backup `10-phone-dev-tunnel.sh.bak-20261229`), old Termux keeper and autossh stopped, new keeper started.

## Check

- server-100: `<IP address>:22220`, `22221`, `3130` listening; `<IP address>:22220` sends `SSH-2.0-OpenSSH_10.5`.
- `android-s21-network-adb.service`: `status=ok target=<IP address>:22221 model=<device model> serial=<device serial>`.
- `userio-phone` 3/3 Running. Through the pod's 18080: MCP `initialize` → `android-remote-control-mcp-s21 1.10.0`;
  `tools/call android_s21_list_storage_locations` answered with the storage list (read-only, no call, no SMS).
- One-hour watch of the `mcp` restartCount (done 30.12): stable at 142 from 04:28 MSK to 06:39 MSK (2h+). The 04:28 MSK
  restart was not a tunnel crash: k3s on server-88 restarted (`ActiveEnterTimestamp` 04:26:07 MSK), so kubelet killed all
  three containers together (`link`/`sms` exit 137, `mcp` ssh exit 0 — a clean close, not the crash-loop's 255).
  Six short `mcp` restarts earlier that night (restartCount 135→142) match the documented "restarts on every real tunnel
  outage" caveat. Full chain re-proven 30.12 06:38 MSK: from server-100 through `<IP address>:18080` (proxyd →
  `userio-phone` svc → pod `mcp` ssh tunnel → phone 8080), MCP `initialize` and the read-only
  `android_s21_list_storage_locations` answered with the storage list; no call, no SMS, no key changes, BezVPN untouched.

## Left

- The NoticePlace mesh tunnels to server-88/44 (`15-noticeplace-mesh-tunnels.sh`, also Termux autossh with `-R 22220/22221`)
  hit the same UID filter; not part of this item.
- `mcp` still restarts on every real tunnel outage. A softer design (wait for a banner instead of exiting) belongs to
  a separate item.
