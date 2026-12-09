import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";
import { telegramAccountCard } from "../deploy/telegram-qr-connector/account-card.mjs";

// Valid offline QR PNGs with identical headers and different token images.
// These are fixtures, not Telegram login tokens; no provider is contacted.
const qrImages = [
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACUAAAAlAQAAAADt5R2uAAAASXRFWHRGaXh0dXJlAE9mZmxpbmUgUVIgaW1hZ2UgdXNlZCB0byBjaGVjayByZWZyZXNoZWQgVGVsZWdyYW0gbG9naW4gcmVuZGVyaW5nv0M6YAAAANFJREFUeJxj/M/AwPCTiYGBgYEBmWT5qPdpww7G78/XX5Jk+tuoU8TAxPA3hIGBieFPBQMD4/dbuy9LMv10OfmQgeH/v5v1P1i+z7rizcDy78bn3BgmNhX53w2MXw31izcw/J7wmP8HE8t9cS0Ghi9X//+sYOKYwRLHwPA5oEvrB+OfUi7lW0w/3zj9Y2DiOPt6GwPT9/frNjEw/v++7yAzwwcJ2bAfLOy732xlYPgSc5utguFLYMShHywM7EnrtzF8v6Uc94Pppw3/HwZGHL4AAFP6Uux5D65SAAAAAElFTkSuQmCC",
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACUAAAAlAQAAAADt5R2uAAAASXRFWHRGaXh0dXJlAE9mZmxpbmUgUVIgaW1hZ2UgdXNlZCB0byBjaGVjayByZWZyZXNoZWQgVGVsZWdyYW0gbG9naW4gcmVuZGVyaW5nv0M6YAAAANBJREFUeJxj/M/AwPCTiYGBgYEBmWT4ILnCoYKJff9teQamvxVGRQxMDIxLGRiYGBhmNTAwfr8v+GMm4wdVh9cWDP+/hdf/YPmqceQhA8NXRQGGCoY/3PwXfjB+OPtygRET0zTZZQxMXKGGogyMHyc8Ui1g/P46iV2X4UPD77c/mJg+z1VuYPx64cCvSibG1QtfMzB8Yz7F+oPx/7d/dewMH6RzAn+wsO9mm8bA8CXgMesPFgbmz1/rWBgYA279YPh+p8XpB8tPa51oBkYcvgAAELVMDO3zWh8AAAAASUVORK5CYII="
];
const source = readFileSync(new URL("../deploy/telegram-qr-connector/server.mjs", import.meta.url), "utf8");
const cardStart = source.indexOf("function esc(v)");
const cardEnd = source.indexOf("async function refreshAccounts(force)", cardStart);
const renderStart = source.indexOf("function render(list)");
const renderEnd = source.indexOf("async function poll()", renderStart);
assert.ok(cardStart > 0 && cardEnd > cardStart && renderStart > 0 && renderEnd > renderStart);
const browserFunctions = source.slice(cardStart, cardEnd) + source.slice(renderStart, renderEnd);

function page() {
  const elements = new Map([
    ["old-sessions", {}], ["account-summary", {}],
  ]);
  for (const id of ["cards", "old-cards"]) {
    elements.set(id, {
      insertAdjacentHTML(_position, html) {
        const elementId = html.match(/<section[^>]* id="([^"]+)"/)[1];
        const element = { html, input: { value: "" }, remove() { elements.delete(elementId); } };
        elements.set(elementId, element);
      },
    });
  }
  const context = vm.createContext({
    document: { getElementById: id => elements.get(id) },
    accounts: new Map(), seen: new Map(), prefix: "/telegram-qr", telegramAccountCard,
  });
  vm.runInContext(browserFunctions, context);
  return { render: context.render, card: () => elements.get("card-account-1") };
}

test("Telegram login page replaces an expired QR even when the PNG prefix is unchanged", () => {
  assert.equal(qrImages[0].slice(0, 80), qrImages[1].slice(0, 80));
  assert.notEqual(qrImages[0], qrImages[1]);
  const view = page();
  const session = { id: "account-1", status: "waiting", mode: "qr", qr: qrImages[0] };
  view.render([session]);
  assert.ok(view.card().html.includes(qrImages[0]));

  view.render([{ ...session, qr: qrImages[1] }]);
  assert.ok(view.card().html.includes(qrImages[1]), "the new QR must reach the displayed image");
  assert.ok(!view.card().html.includes(qrImages[0]), "the expired QR must be removed");
});

for (const status of ["code-required", "password-required"]) {
  test(`unchanged ${status} polling preserves the form and entered value`, () => {
    const view = page();
    const session = { id: "account-1", status, mode: "qr", qr: qrImages[0], promptSeq: 1 };
    view.render([session]);
    const card = view.card();
    card.input.value = "partially-entered-fixture";

    view.render([{ ...session }]);
    assert.equal(view.card(), card, "polling must not replace an unchanged form");
    assert.equal(view.card().input.value, "partially-entered-fixture");
  });
}
