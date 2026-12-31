// SPDX-License-Identifier: MIT
// Registrar policy for the GSM2SIP Android transport, independent of Android I/O.
package com.callagent.gateway.net

class PublicSipEndpoints private constructor(private val endpoints: List<Endpoint>) {
    data class Endpoint(val host: String, val port: Int) {
        override fun toString() = "$host:$port"
    }

    /** The network identity must change when the bound network or local IP changes. */
    data class Route(val endpoint: Endpoint, val network: String)
    data class Selection(val route: Route, val delayMs: Long)

    private data class Retry(val until: Long, val nextDelay: Long)
    private val retries = mutableMapOf<Route, Retry>()
    private var selected = Route(endpoints.first(), LEGACY_NETWORK)
    private var registeredRoute: Route? = null
    // Authentication and configuration failures are not evidence of an
    // unavailable server. Quiesce until an explicit retry or configuration change.
    private var rejected = false

    @Synchronized fun current(): Endpoint = selected.endpoint

    /** Do not mark a candidate healthy until its authenticated REGISTER completes. */
    @Synchronized fun select(networks: List<String>, now: Long, commit: Boolean = true): Selection? {
        val routes = networks.distinct().flatMap { network ->
            endpoints.map { Route(it, network) }
        }
        if (routes.isEmpty()) return null
        if (commit) retries.keys.retainAll(routes.toSet())
        val registered = registeredRoute?.takeIf { it in routes }
        if (registered != null) {
            if (commit) selected = registered
            return Selection(registered, 0)
        }
        if (commit) registeredRoute = null
        if (rejected) {
            // Moving networks must not make shared bad credentials retry
            // against all configured registrars.
            val blocked = selected.takeIf { it in routes }
                ?: routes.firstOrNull { it.endpoint == selected.endpoint } ?: routes.first()
            if (commit) selected = blocked
            return Selection(blocked, Long.MAX_VALUE)
        }
        val candidates = routes.map { Selection(it, holdOff(it, now)) }
        val ready = candidates.filter { it.delayMs == 0L }
        val next = ready.firstOrNull { it.route == selected }
            ?: ready.firstOrNull()
            ?: candidates.minByOrNull { it.delayMs }!!
        if (commit) selected = next.route
        return next
    }

    @Synchronized fun holdOff(route: Route, now: Long): Long =
        if (rejected) Long.MAX_VALUE
        else ((retries[route]?.until ?: now) - now).coerceAtLeast(0)

    @Synchronized fun failed(route: Route, now: Long, unavailable: Boolean): Long {
        if (route == registeredRoute) registeredRoute = null
        if (!unavailable) {
            if (route == selected) rejected = true
            return Long.MAX_VALUE
        }
        val delay = retries[route]?.nextDelay ?: MIN_DELAY
        retries[route] = Retry(now + delay, (delay * 2).coerceAtMost(MAX_DELAY))
        return delay
    }

    @Synchronized fun registered(route: Route) {
        if (route != selected) return
        retries.remove(route)
        rejected = false
        registeredRoute = route
    }

    @Synchronized fun retryNow(route: Route) {
        if (route != selected) return
        retries.remove(route)
        rejected = false
    }

    @Synchronized fun clearRegistration() {
        registeredRoute = null
    }

    @Synchronized fun readback(): String? = registeredRoute?.endpoint?.toString()

    // Compatibility for earlier source consumers; the Android integration below
    // uses explicit route identity and the elapsed-realtime clock.
    @Synchronized fun holdOff(endpoint: Endpoint, now: Long): Long =
        holdOff(Route(endpoint, selected.network), now)

    @Synchronized fun failed(endpoint: Endpoint, now: Long): Long =
        failed(Route(endpoint, selected.network), now, true)

    @Synchronized fun advance(endpoint: Endpoint, now: Long = System.nanoTime() / 1_000_000L): Boolean {
        if (endpoint != current() || registeredRoute != null) return false
        val before = selected
        return select(listOf(before.network), now)?.route != before
    }

    @Synchronized fun registered(endpoint: Endpoint) =
        registered(Route(endpoint, selected.network))

    companion object {
        private const val MIN_DELAY = 15_000L
        private const val MAX_DELAY = 300_000L
        private const val LEGACY_NETWORK = "default"
        private val hostAndPort = Regex("""([A-Za-z0-9](?:[A-Za-z0-9.-]{0,251}[A-Za-z0-9])?):([0-9]{1,5})""")

        fun parse(server: String): PublicSipEndpoints? {
            if (',' !in server && ':' !in server) return null
            val entries = server.split(',')
            require(entries.size in 1..8)
            val endpoints = entries.map {
                val match = requireNotNull(hostAndPort.matchEntire(it.trim()))
                val port = match.groupValues[2].toInt()
                require(port in 1..65535)
                Endpoint(match.groupValues[1].lowercase(), port)
            }
            require(endpoints.distinct().size == endpoints.size)
            return PublicSipEndpoints(endpoints)
        }

        fun unavailable(status: Int?, timedOut: Boolean): Boolean =
            timedOut || status == 408 || status in setOf(500, 502, 503, 504)
    }
}
