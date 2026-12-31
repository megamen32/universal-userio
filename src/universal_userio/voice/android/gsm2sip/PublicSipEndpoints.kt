// SPDX-License-Identifier: MIT
package com.callagent.gateway.net

import java.net.InetSocketAddress

/**
 * One account's UDP REGISTER policy. The bridge owns sockets, DNS, authentication,
 * retransmissions and the call-idle gate. All times are elapsed milliseconds.
 */
class PublicSipEndpoints private constructor(private val endpoints: List<Endpoint>) {
    data class Endpoint(val host: String, val port: Int)

    /** An identity for a single bound socket lifetime, not a network name. */
    class Binding internal constructor()
    class Attempt internal constructor()

    data class RegisterKey private constructor(val callId: String, val sequence: Long, val branch: String) {
        companion object {
            private val cseq = Regex("""([0-9]{1,10})[ \t]+REGISTER""")
            private val branch = Regex("""branch=(z9hG4bK[A-Za-z0-9.!%*_+`'~\-]+)""",
                RegexOption.IGNORE_CASE)

            fun fromHeaders(callId: String?, cseqValue: String?, via: String?): RegisterKey? {
                val id = callId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
                val value = cseq.matchEntire(cseqValue?.trim() ?: return null) ?: return null
                val sequence = value.groupValues[1].toLong().takeIf { it < 2_147_483_648L } ?: return null
                val branches = via?.substringBefore(',')?.split(';')?.drop(1)
                    ?.mapNotNull { branch.matchEntire(it.trim())?.groupValues?.get(1) } ?: return null
                val topBranch = branches.singleOrNull()?.takeIf { it.startsWith("z9hG4bK") } ?: return null
                return RegisterKey(id, sequence, topBranch)
            }
        }
    }

    enum class Response { IGNORED, PROVISIONAL, CHALLENGE, CONFIRMED, REJECTED, UNAVAILABLE }

    private data class Retry(val until: Long, val nextDelay: Long)
    private data class Pending(
        val attempt: Attempt,
        val peer: InetSocketAddress,
        val key: RegisterKey,
        val deadline: Long,
        val challenge: Int? = null,
        val authRetries: Int = 0,
    )

    private var binding = Binding()
    private var index = 0
    private var canRotate = false
    private var rejected = false
    private var confirmed: Endpoint? = null
    private var pending: Pending? = null
    private val retries = mutableMapOf<Endpoint, Retry>()

    /** Call on socket/network replacement or stop, before accepting any new callbacks. */
    @Synchronized fun replaceBinding(networkChanged: Boolean): Binding {
        binding = Binding()
        pending = null
        confirmed = null
        if (networkChanged) {
            retries.clear()
            index = 0
            canRotate = false
        }
        return binding
    }

    @Synchronized fun readback(): Endpoint? = confirmed

    /**
     * Pick a candidate, not a confirmed route. Only an unavailable REGISTER permits
     * moving away from the current candidate, and only while switching is allowed.
     */
    @Synchronized fun target(network: Binding, now: Long, maySwitch: Boolean): Endpoint? {
        if (network !== binding || pending != null || rejected) return null
        if (maySwitch && canRotate) {
            val next = (1..endpoints.size).asSequence().map { (index + it) % endpoints.size }
                .firstOrNull { ready(endpoints[it], now) } ?: return null
            index = next
            canRotate = false
        }
        return endpoints[index].takeIf { ready(it, now) }
    }

    /** Local candidate preparation (e.g. bound DNS/socket send) failed before a reply. */
    @Synchronized fun transportUnavailable(network: Binding, endpoint: Endpoint, now: Long): Boolean {
        if (network !== binding || endpoint != endpoints[index] || pending != null || rejected || !ready(endpoint, now))
            return false
        fail(now, true)
        return true
    }

    /** Arm before sending. Retransmit the same wire request; do not call begin again. */
    @Synchronized fun begin(
        network: Binding, endpoint: Endpoint, peer: InetSocketAddress, key: RegisterKey,
        now: Long, deadline: Long,
    ): Attempt? {
        if (network !== binding || pending != null || rejected || endpoint != endpoints[index] ||
            !ready(endpoint, now) || peer.isUnresolved || peer.port != endpoint.port || deadline <= now
        ) return null
        val attempt = Attempt()
        pending = Pending(attempt, peer, key, deadline)
        canRotate = false
        return attempt
    }

    /**
     * Consume an auth challenge before sending the authenticated REGISTER. The bridge
     * builds Authorization (401) or Proxy-Authorization (407) using its existing SIP stack.
     * The deadline still belongs to the original REGISTER operation.
     */
    @Synchronized fun authenticate(
        network: Binding, attempt: Attempt, status: Int, key: RegisterKey, now: Long,
    ): Boolean {
        val p = pending ?: return false
        if (network !== binding || attempt !== p.attempt || p.challenge != status || now >= p.deadline ||
            key.callId != p.key.callId || key.sequence <= p.key.sequence || key.branch == p.key.branch
        ) return false
        pending = p.copy(key = key, challenge = null, authRetries = p.authRetries + 1)
        return true
    }

    /** A malformed/unsupported challenge or an explicit local credential refusal is not an outage. */
    @Synchronized fun rejectChallenge(network: Binding, attempt: Attempt, now: Long): Boolean {
        val p = pending ?: return false
        if (network !== binding || attempt !== p.attempt || p.challenge == null || now >= p.deadline)
            return false
        fail(now, false)
        return true
    }

    /** Feed parsed SIP response headers and the actual UDP source from the receiving socket. */
    @Synchronized fun receive(
        network: Binding, source: InetSocketAddress, key: RegisterKey?, status: Int, now: Long,
        staleWithNewNonce: Boolean = false,
    ): Response {
        val p = pending ?: return Response.IGNORED
        if (network !== binding || source != p.peer || key != p.key ||
            now >= p.deadline || p.challenge != null
        ) return Response.IGNORED
        return when (status) {
            in 100..199 -> Response.PROVISIONAL
            200 -> {
                confirmed = endpoints[index]
                retries.remove(endpoints[index])
                pending = null
                Response.CONFIRMED
            }
            401, 407 -> if (p.authRetries == 0 || (p.authRetries == 1 && staleWithNewNonce)) {
                pending = p.copy(challenge = status)
                Response.CHALLENGE
            } else {
                fail(now, false)
                Response.REJECTED
            }
            408, 500, 502, 503, 504 -> {
                fail(now, true)
                Response.UNAVAILABLE
            }
            in 200..699 -> {
                fail(now, false)
                Response.REJECTED
            }
            else -> Response.IGNORED
        }
    }

    /** Fire at the original deadline, even when a challenge or provisional reply arrived. */
    @Synchronized fun timeout(network: Binding, attempt: Attempt, now: Long): Response {
        val p = pending ?: return Response.IGNORED
        if (network !== binding || attempt !== p.attempt || now < p.deadline) return Response.IGNORED
        // Do not turn an unhandled auth challenge into a reason to try another registrar.
        val unavailable = p.challenge == null
        fail(now, unavailable)
        return if (unavailable) Response.UNAVAILABLE else Response.REJECTED
    }

    /** A manual/operator retry after an explicit refusal; never triggered by network changes. */
    @Synchronized fun retryRejected(network: Binding): Boolean {
        if (network !== binding || !rejected) return false
        rejected = false
        retries.remove(endpoints[index])
        return true
    }

    private fun ready(endpoint: Endpoint, now: Long) = (retries[endpoint]?.until ?: now) <= now

    private fun fail(now: Long, unavailable: Boolean) {
        val endpoint = endpoints[index]
        if (unavailable) {
            val delay = retries[endpoint]?.nextDelay ?: 15_000L
            retries[endpoint] = Retry(now + delay, (delay * 2).coerceAtMost(300_000L))
        }
        rejected = !unavailable
        confirmed = null
        pending = null
        canRotate = unavailable
    }

    companion object {
        private val hostAndPort = Regex("""([A-Za-z0-9](?:[A-Za-z0-9.-]{0,251}[A-Za-z0-9])?):([0-9]{1,5})""")

        /** A bare host preserves the bridge's existing single-host configuration. */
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
    }
}
