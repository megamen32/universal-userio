#!/usr/bin/env python3
"""Install UserIO's registrar policy on the pinned, network-bound GSM2SIP source.

The deployment has to materialize its own device/network configuration first.
This overlay never reads or generates configuration; it only changes Kotlin source.
"""
import argparse
from pathlib import Path
import subprocess

BASE = Path("app/src/main/java/com/callagent/gateway")
UPSTREAM = "aa5e1444fe443d90868b1ad8390ade79cc9af0ca"
POLICY = Path(__file__).with_name("PublicSipEndpoints.kt")


def replacement(source, before, after):
    """Refuse an unknown source shape rather than applying a partial patch."""
    if source.count(after) == 1:
        return source
    if source.count(before) != 1:
        raise ValueError(f"source contract mismatch: {before.splitlines()[0]}")
    return source.replace(before, after, 1)


def transforms():
    return {
        "net/SipWifiNetwork.kt": [
            (
                "val endpoint: PublicSipEndpoints.Endpoint? = null\n    )",
                """val endpoint: PublicSipEndpoints.Endpoint? = null,
        val publicDelayMs: Long = 0L
    ) {
        val publicNetworkId: String get() = "${network.networkHandle}:$localIp"
    }""",
            ),
            (
                "fun find(context: Context, configuredServer: String, failedWifi: Network? = null): Route?",
                "fun find(context: Context, configuredServer: String, failedWifi: Network? = null, commitPublic: Boolean = true): Route?",
            ),
            (
                "        return vpn ?: wifi?.takeUnless { it.network == failedWifi } ?: mobile ?: wifi",
                """        if (public != null) {
            val candidates = listOfNotNull(wifi, mobile)
            val choice = public.select(candidates.map { it.publicNetworkId },
                android.os.SystemClock.elapsedRealtime(), commitPublic) ?: return null
            return candidates.first { it.publicNetworkId == choice.route.network }.copy(
                server = choice.route.endpoint.host, endpoint = choice.route.endpoint,
                publicDelayMs = choice.delayMs)
        }
        return vpn ?: wifi?.takeUnless { it.network == failedWifi } ?: mobile ?: wifi""",
            ),
        ],
        "sip/SipClient.kt": [
            (
                "    private val publicEndpoint: PublicSipEndpoints.Endpoint? = null\n) {",
                """    private val publicEndpoint: PublicSipEndpoints.Endpoint? = null
) {
    private val publicRoute = if (publicEndpoint != null && sipNetwork != null)
        PublicSipEndpoints.Route(publicEndpoint, "${sipNetwork.networkHandle}:$localIp") else null
    init {
        require((publicEndpoints == null && publicEndpoint == null) ||
            (publicEndpoints != null && publicRoute != null))
    }""",
            ),
            (
                "            val endpoint = publicEndpoint\n            val hold = if",
                "            val endpoint = publicRoute\n            val hold = if",
            ),
            (
                '            if (hold > 0) {\n                Log.d(TAG, "REGISTER held off',
                '            if (hold == Long.MAX_VALUE) return false\n            if (hold > 0) {\n                Log.d(TAG, "REGISTER held off',
            ),
            (
                """            val next = if (publicEndpoints != null && endpoint != null)
                publicEndpoints.failed(endpoint, android.os.SystemClock.elapsedRealtime())
            else RegisterBackoff.onFailure()
            registerFailures++
            uiLog("REGISTER failed — next attempt in ${next / 1000}s")""",
                """            val unavailable = PublicSipEndpoints.unavailable(failedStatus, timedOut)
            val next = if (publicEndpoints != null && endpoint != null)
                publicEndpoints.failed(endpoint, android.os.SystemClock.elapsedRealtime(), unavailable)
            else RegisterBackoff.onFailure()
            registerFailures++
            if (next == Long.MAX_VALUE) uiLog("REGISTER rejected — manual retry required")
            else uiLog("REGISTER failed — next attempt in ${next / 1000}s")""",
            ),
            (
                "if (publicEndpoints != null && PublicSipEndpoints.unavailable(failedStatus, timedOut))",
                "if (publicEndpoints != null && unavailable)",
            ),
            (
                "        if (publicEndpoints == null) RegisterBackoff.reset()",
                """        if (publicEndpoints != null && publicRoute != null)
            publicEndpoints.retryNow(publicRoute)
        else RegisterBackoff.reset()""",
            ),
            (
                "            publicEndpoint?.let { publicEndpoints?.registered(it) }",
                "            publicRoute?.let { publicEndpoints?.registered(it) }",
            ),
        ],
        "service/GatewayService.kt": [
            (
                """        val route = if (SipWifiNetwork.requiredOnThisDevice())
            SipWifiNetwork.find(this, cfgServer, failedWifiNetwork) else null""",
                """        val route = if (SipWifiNetwork.requiredOnThisDevice())
            SipWifiNetwork.find(this, cfgServer, failedWifiNetwork, commitPublic = false) else null""",
            ),
            (
                """        val notRegistered = sipClient?.registered != true
        //""",
                """        val notRegistered = sipClient?.registered != true
        val registrarChanged = route?.endpoint?.let {
            route.publicEndpoints != null &&
                (sipClient?.serverDomain != it.host || sipClient?.serverPort != it.port)
        } ?: false
        //""",
            ),
            (
                "        if (notRegistered && !ipChanged && !networkChanged && sipClient != null &&",
                "        if (notRegistered && !ipChanged && !networkChanged && !registrarChanged && sipClient != null &&",
            ),
            (
                "        if (ipChanged || networkChanged || notRegistered) {",
                """        if (route?.publicEndpoints != null && route.publicDelayMs > 0 && sipClient != null) return
        if (ipChanged || networkChanged || registrarChanged || notRegistered) {""",
            ),
            (
                """        if (publicEndpoints != null && publicEndpoint != null) {
            sip.onRegistrationUnavailable = {
                android.os.Handler(mainLooper).post {
                    if (sipClient === sip && !stopped && !initializing.get() && orchIdle() &&
                        !sip.registered && publicEndpoints.advance(publicEndpoint)) {
                        reconnect()
                    }
                }
            }
        }""",
                """        if (publicEndpoints != null && publicEndpoint != null && route != null) {
            val handler = android.os.Handler(mainLooper)
            val recheck = object : Runnable {
                override fun run() {
                    if (sipClient !== sip || stopped || sip.registered) return
                    if (initializing.get() || !orchIdle()) {
                        handler.postDelayed(this, 1_000L)
                        return
                    }
                    val next = SipWifiNetwork.find(this@GatewayService, cfgServer,
                        failedWifiNetwork, commitPublic = false) ?: return
                    if (next.publicDelayMs == Long.MAX_VALUE) return
                    // The current client owns its bounded retry. Only a
                    // different candidate needs a new socket and registration.
                    if (next.publicNetworkId == route.publicNetworkId &&
                        next.endpoint == publicEndpoint) return
                    if (next.publicDelayMs > 0) {
                        handler.postDelayed(this, next.publicDelayMs)
                    } else {
                        reconnect()
                    }
                }
            }
            sip.onRegistrationUnavailable = {
                handler.removeCallbacks(recheck)
                handler.post(recheck)
            }
        }""",
            ),
            (
                'return SipWifiNetwork.find(this, cfgServer, failedWifiNetwork)?.localIp ?: "0.0.0.0"',
                'return SipWifiNetwork.find(this, cfgServer, failedWifiNetwork, commitPublic = false)?.localIp ?: "0.0.0.0"',
            ),
        ],
    }


def plan(source):
    updates = {}
    for filename, rules in transforms().items():
        target = source / BASE / filename
        if not target.is_file() or target.is_symlink():
            raise ValueError(f"expected source file: {filename}")
        original = target.read_text()
        updated = original
        for before, after in rules:
            updated = replacement(updated, before, after)
        if updated != original:
            updates[target] = updated
    target = source / BASE / "net/PublicSipEndpoints.kt"
    if not target.is_file() or target.is_symlink():
        raise ValueError("the baseline public registrar integration must be materialized")
    code = POLICY.read_text()
    if target.read_text() != code:
        updates[target] = code
    return updates


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("--check", action="store_true", help="check the source contract without writing")
    args = parser.parse_args()
    source = args.source.resolve()
    commit = subprocess.check_output(["git", "-C", str(source), "rev-parse", "HEAD"], text=True).strip()
    if commit != UPSTREAM:
        raise SystemExit("refusing unpinned GSM2SIP source")
    updates = plan(source)
    if not args.check:
        for path, content in updates.items():
            path.write_text(content)
    print(f"{'Would update' if args.check else 'Updated'} {len(updates)} Kotlin source files")


if __name__ == "__main__":
    main()
