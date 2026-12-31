import com.callagent.gateway.net.PublicSipEndpoints

fun main() {
    val now = System.nanoTime() / 1_000_000L
    val policy = checkNotNull(PublicSipEndpoints.parse("sip.example.test:5060,sip.example.test:5062,sip.example.test:5064"))
    val primary = policy.current()
    val cooled = PublicSipEndpoints.Endpoint("sip.example.test", 5062)
    val ready = PublicSipEndpoints.Endpoint("sip.example.test", 5064)
    policy.failed(cooled, now)
    policy.failed(primary, now)
    check(policy.advance(primary)) { "No alternative selected" }
    check(policy.current() == ready) { "Selected a cooling registrar instead of the ready third endpoint" }
    println("PASS: cooling endpoints do not hide an eligible backup")
}
