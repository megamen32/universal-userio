import com.callagent.gateway.net.PublicSipEndpoints
import com.callagent.gateway.net.PublicSipEndpoints.RegisterKey
import com.callagent.gateway.net.PublicSipEndpoints.Response
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.SocketTimeoutException
import java.security.MessageDigest
import java.util.UUID

private val loopback = InetAddress.getByName("127.0.0.1")
private fun socket() = DatagramSocket(0, loopback).apply { soTimeout = 1_000 }
private fun DatagramSocket.endpoint() = "localhost:$localPort"
private fun DatagramSocket.sendTo(text: String, peer: InetSocketAddress) {
    val bytes = text.toByteArray(Charsets.UTF_8)
    send(DatagramPacket(bytes, bytes.size, peer))
}

private fun DatagramSocket.read(): Wire {
    val packet = DatagramPacket(ByteArray(4096), 4096)
    receive(packet)
    val lines = String(packet.data, 0, packet.length, Charsets.UTF_8).split("\r\n")
    val headers = lines.drop(1).takeWhile { it.isNotEmpty() }.associate {
        it.substringBefore(':').lowercase() to it.substringAfter(':').trim()
    }
    return Wire(lines.first(), headers, packet.socketAddress as InetSocketAddress)
}

private data class Wire(val start: String, val headers: Map<String, String>, val source: InetSocketAddress) {
    val callId get() = headers.getValue("call-id")
    val cseq get() = headers.getValue("cseq")
    val via get() = headers.getValue("via")
    val key get() = RegisterKey.fromHeaders(callId, cseq, via)

    fun response(
        status: String, call: String = callId, seq: String = cseq, topVia: String = via,
        extra: String = "",
    ) = "SIP/2.0 $status\r\nVia: $topVia\r\nCall-ID: $call\r\nCSeq: $seq\r\n" +
        "From: ${headers["from"]}\r\nTo: ${headers["to"]};tag=mock\r\n${extra}Content-Length: 0\r\n\r\n"
}

private fun PublicSipEndpoints.feed(
    network: PublicSipEndpoints.Binding, response: Wire, now: Long,
): Response {
    check(response.start.startsWith("SIP/2.0 "))
    return receive(network, response.source, response.key, response.start.split(' ')[1].toInt(), now)
}

private fun policy(vararg servers: DatagramSocket) =
    checkNotNull(PublicSipEndpoints.parse(servers.joinToString(",") { it.endpoint() }))

private data class Request(val wire: String, val key: RegisterKey)
private fun request(
    client: DatagramSocket, peer: DatagramSocket, id: String = UUID.randomUUID().toString(),
    sequence: Int = 1, auth: String = "", user: String = "fixture",
): Request {
    val uri = "sip:${peer.endpoint()}"
    val branch = "z9hG4bK${UUID.randomUUID()}"
    val via = "SIP/2.0/UDP ${client.endpoint()};branch=$branch;rport"
    val sequenceHeader = "$sequence REGISTER"
    val wire = "REGISTER $uri SIP/2.0\r\nVia: $via\r\nMax-Forwards: 70\r\n" +
        "From: <sip:$user@localhost>;tag=client\r\nTo: <sip:$user@localhost>\r\n" +
        "Call-ID: $id\r\nCSeq: $sequenceHeader\r\n" +
        "Contact: <sip:$user@${client.endpoint()}>\r\nExpires: 120\r\n${auth}Content-Length: 0\r\n\r\n"
    return Request(wire, checkNotNull(RegisterKey.fromHeaders(id, sequenceHeader, via)))
}

private fun timeoutAndCorrelate() {
    socket().use { client -> socket().use { primary -> socket().use { backup ->
        val p = policy(primary, backup)
        val network = p.replaceBinding(networkChanged = true)
        val first = checkNotNull(p.target(network, 0, maySwitch = true))
        check(first.port == primary.localPort)
        val initial = request(client, primary)
        val a = checkNotNull(p.begin(network, first, primary.localSocketAddress as InetSocketAddress,
            initial.key, 0, 100))
        client.sendTo(initial.wire, primary.localSocketAddress as InetSocketAddress)
        val expired = primary.read()
        client.soTimeout = 50
        check(runCatching { client.read() }.exceptionOrNull() is SocketTimeoutException)
        client.soTimeout = 1_000
        check(p.timeout(network, a, 99) == Response.IGNORED)
        check(p.timeout(network, a, 100) == Response.UNAVAILABLE)
        check(p.target(network, 101, maySwitch = false) == null)
        val second = checkNotNull(p.target(network, 101, maySwitch = true))
        check(second.port == backup.localPort && p.readback() == null)
        val req = request(client, backup)
        val b = checkNotNull(p.begin(network, second, backup.localSocketAddress as InetSocketAddress,
            req.key, 101, 200))
        client.sendTo(req.wire, backup.localSocketAddress as InetSocketAddress)
        val current = backup.read()
        check(p.timeout(network, a, 150) == Response.IGNORED)
        primary.sendTo(current.response("200 OK"), current.source)
        check(p.feed(network, client.read(), 150) == Response.IGNORED)
        for (invalid in listOf(
            current.response("200 OK", call = expired.callId),
            current.response("200 OK", seq = "2 REGISTER"),
            current.response("200 OK", seq = "1 INVITE"),
            current.response("200 OK", topVia = expired.via + "," + current.via),
        )) {
            backup.sendTo(invalid, current.source)
            check(p.feed(network, client.read(), 150) == Response.IGNORED)
        }
        backup.sendTo(current.response("100 Trying"), current.source)
        check(p.feed(network, client.read(), 150) == Response.PROVISIONAL && p.readback() == null)
        backup.sendTo(current.response("200 OK"), current.source)
        check(p.feed(network, client.read(), 199) == Response.CONFIRMED)
        check(p.readback() == second && p.timeout(network, b, 200) == Response.IGNORED)
    } } }
}

private fun md5(text: String): String = MessageDigest.getInstance("MD5")
    .digest(text.toByteArray()).joinToString("") { "%02x".format(it) }

private fun auth(proxy: Boolean, reject: Boolean) {
    socket().use { client -> socket().use { registrar -> socket().use { backup ->
        val p = policy(registrar, backup)
        val network = p.replaceBinding(true)
        val first = checkNotNull(p.target(network, 0, true))
        val peer = registrar.localSocketAddress as InetSocketAddress
        val user = UUID.randomUUID().toString()
        val secret = UUID.randomUUID().toString()
        val nonce = UUID.randomUUID().toString()
        val realm = "fixture.test"
        val status = if (proxy) 407 else 401
        val authenticate = if (proxy) "Proxy-Authenticate" else "WWW-Authenticate"
        val authorization = if (proxy) "Proxy-Authorization" else "Authorization"
        val initial = request(client, registrar, user = user)
        val attempt = checkNotNull(p.begin(network, first, peer, initial.key, 0, 100))
        client.sendTo(initial.wire, peer)
        val original = registrar.read()
        registrar.sendTo(original.response("$status Challenge",
            extra = "$authenticate: Digest realm=\"$realm\", nonce=\"$nonce\"\r\n"), original.source)
        val challenge = client.read()
        check(p.feed(network, challenge, 10) == Response.CHALLENGE && p.readback() == null)
        val serverNonce = challenge.headers.getValue(authenticate.lowercase()).substringAfter("nonce=\"").substringBefore('"')
        val uri = original.start.split(' ')[1]
        val digest = md5("${md5("$user:$realm:$secret")}:$serverNonce:${md5("REGISTER:$uri")}")
        val authHeader = "$authorization: Digest username=\"$user\", realm=\"$realm\", " +
            "nonce=\"$serverNonce\", uri=\"$uri\", response=\"$digest\"\r\n"
        val retry = request(client, registrar, original.callId, 2, authHeader, user)
        check(!p.authenticate(network, attempt, status, initial.key, 11))
        check(p.authenticate(network, attempt, status, retry.key, 11))
        client.sendTo(retry.wire, peer)
        val authenticated = registrar.read()
        val expected = md5("${md5("$user:$realm:$secret")}:$nonce:${md5("REGISTER:$uri")}")
        check(authenticated.headers.getValue(authorization.lowercase()).contains("response=\"$expected\""))
        registrar.sendTo(original.response("200 OK"), original.source)
        check(p.feed(network, client.read(), 12) == Response.IGNORED)
        registrar.sendTo(authenticated.response(if (reject) "$status Rejected" else "200 OK"),
            authenticated.source)
        if (reject) {
            check(p.feed(network, client.read(), 13) == Response.REJECTED && p.readback() == null)
            check(p.target(network, 14, true) == null)
            val rebound = p.replaceBinding(true)
            check(p.target(rebound, 15_013, true) == null)
            check(!p.retryRejected(network) && p.retryRejected(rebound))
            check(p.target(rebound, 15_014, true) == first)
        } else {
            check(p.feed(network, client.read(), 13) == Response.CONFIRMED && p.readback() == first)
        }
    } } }
}

private fun networkChange() {
    socket().use { oldSocket -> socket().use { newSocket -> socket().use { registrar ->
        val p = policy(registrar)
        val old = p.replaceBinding(true)
        val target = checkNotNull(p.target(old, 0, true))
        val peer = registrar.localSocketAddress as InetSocketAddress
        val oldRequest = request(oldSocket, registrar)
        checkNotNull(p.begin(old, target, peer, oldRequest.key, 0, 100))
        oldSocket.sendTo(oldRequest.wire, peer)
        val initial = registrar.read()
        registrar.sendTo(initial.response("200 OK"), initial.source)
        check(p.feed(old, oldSocket.read(), 10) == Response.CONFIRMED)
        val refresh = request(oldSocket, registrar, initial.callId, 2)
        val a = checkNotNull(p.begin(old, target, peer, refresh.key, 11, 100))
        oldSocket.sendTo(refresh.wire, peer)
        val outstanding = registrar.read()
        val fresh = p.replaceBinding(true)
        check(p.readback() == null && p.target(old, 12, true) == null)
        check(p.timeout(old, a, 100) == Response.IGNORED)
        val newRequest = request(newSocket, registrar)
        val b = checkNotNull(p.begin(fresh, target, peer, newRequest.key, 12, 100))
        newSocket.sendTo(newRequest.wire, peer)
        val current = registrar.read()
        registrar.sendTo(outstanding.response("200 OK"), initial.source)
        check(p.feed(old, oldSocket.read(), 13) == Response.IGNORED)
        registrar.sendTo(outstanding.response("200 OK"), current.source)
        check(p.feed(fresh, newSocket.read(), 14) == Response.IGNORED)
        registrar.sendTo(current.response("200 OK"), current.source)
        check(p.feed(fresh, newSocket.read(), 100) == Response.IGNORED)
        check(p.timeout(fresh, b, 100) == Response.UNAVAILABLE && p.readback() == null)
    } } }
}

private fun coolingEndpoints() {
    socket().use { client -> socket().use { primary -> socket().use { cooling -> socket().use { ready ->
        val p = policy(primary, cooling, ready)
        val network = p.replaceBinding(true)
        val first = checkNotNull(p.target(network, 0, true))
        check(first.port == primary.localPort && p.transportUnavailable(network, first, 0))
        val second = checkNotNull(p.target(network, 1, true))
        check(second.port == cooling.localPort && p.transportUnavailable(network, second, 1))
        val third = checkNotNull(p.target(network, 2, true))
        check(third.port == ready.localPort && p.transportUnavailable(network, third, 2))
        check(p.target(network, 3, true) == null)
        val rebound = p.replaceBinding(networkChanged = false)
        val primaryAgain = checkNotNull(p.target(rebound, 15_000, true))
        check(primaryAgain == first && p.transportUnavailable(rebound, primaryAgain, 15_000))
        check(p.target(rebound, 15_001, true) == second)
        check(p.transportUnavailable(rebound, second, 15_001))
        check(p.target(rebound, 15_002, true) == third)
        val peer = ready.localSocketAddress as InetSocketAddress
        val req = request(client, ready)
        checkNotNull(p.begin(rebound, third, peer, req.key, 15_002, 15_100))
        client.sendTo(req.wire, peer)
        val registered = ready.read()
        ready.sendTo(registered.response("200 OK"), registered.source)
        check(p.feed(rebound, client.read(), 15_003) == Response.CONFIRMED)
        check(p.transportUnavailable(rebound, third, 15_004))
        check(p.target(rebound, 45_000, true) == first)
        check(p.transportUnavailable(rebound, first, 45_000))
        check(p.target(rebound, 45_000, true) == third) { "A cooling second registrar hid a ready third" }
    } } } }
}

fun main(args: Array<String>) {
    when (val scenario = args.single()) {
        "timeout" -> timeoutAndCorrelate()
        "www-auth" -> auth(proxy = false, reject = false)
        "proxy-auth" -> auth(proxy = true, reject = true)
        "network-change" -> networkChange()
        "cooling" -> coolingEndpoints()
        else -> error("Unknown scenario: $scenario")
    }
    println("PASS: ${args.single()}")
}
