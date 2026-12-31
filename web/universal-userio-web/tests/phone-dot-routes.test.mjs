import assert from "node:assert/strict"
import test from "node:test"

import {
  normalizePhoneDotRoutes,
  phoneDotRoutesValidationError,
  routeErrorText,
  updatableDotNames,
  validPhoneDotCaller,
} from "../src/phone-dot-routes.ts"

const snapshot = {
  configured: true,
  routes: [{ caller: "12025550124", dot: "Second" }],
  registered_dots: ["First", "Second"],
  primary_dot: "First",
}

test("normalizes saved routes and drops malformed response entries", () => {
  const value = normalizePhoneDotRoutes({
    configured: true,
    routes: [{ caller: "12025550124", dot: "Second" }, { caller: 1 }, "bad"],
    registered_dots: ["First", "Second", "Second", 7],
    primary_dot: "First",
  })

  assert.deepEqual(value.routes, [{ caller: "12025550124", dot: "Second" }])
  assert.deepEqual(value.registered_dots, ["First", "Second"])
  assert.equal(value.primary_dot, "First")
  assert.equal(updatableDotNames(value).includes("First"), false)
})

test("accepts canonical caller digits and rejects punctuation or national form", () => {
  assert.equal(validPhoneDotCaller("12025550124"), true)
  assert.equal(validPhoneDotCaller("+12025550124"), false)
  assert.equal(validPhoneDotCaller("82025550124"), false)
  assert.equal(validPhoneDotCaller("02025550124"), false)
})

test("validation refuses primary, unknown, alias and duplicate bindings", () => {
  assert.equal(phoneDotRoutesValidationError(snapshot.routes, snapshot), null)
  for (const routes of [
    [{ caller: "12025550124", dot: "First" }],
    [{ caller: "12025550124", dot: "Missing" }],
    [{ caller: "12025550124", dot: "on" }],
    [{ caller: "+12025550124", dot: "Second" }],
    [{ caller: "12025550124", dot: "Second" }, { caller: "12025550124", dot: "Second" }],
  ]) {
    assert.match(phoneDotRoutesValidationError(routes, snapshot), /Строка \d|Сохранение/)
  }
  assert.equal(phoneDotRoutesValidationError([], { ...snapshot, configured: false }), "Сохранение привязок не включено на сервере")
})

test("server error codes become readable messages without hiding the failure", () => {
  assert.match(routeErrorText("phone_dot_map_unavailable"), /недоступен или повреждён/)
  assert.match(routeErrorText("owner required"), /только владельцу/)
  assert.equal(routeErrorText("unexpected"), "unexpected")
})
