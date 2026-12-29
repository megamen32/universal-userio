# Known defects

## Chat snapshot bridge test fails on the installed extension baseline

On 21 November 2026, the test for publishing a canonical chat snapshot to two test HTTP destinations reported a failed result for the second destination. The assertion is in `extensions/vk-inbox/tests/userio-bridge.test.mjs` on line 19. Run `node --test extensions/vk-inbox/tests/userio-bridge.test.mjs` against commit `ee55391` to reproduce. The same assertion failed while verifying the localized ChatGPT send control.
