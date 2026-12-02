// Re-login of an already known Telegram identity must reuse that identity's
// slot instead of allocating a new one. Pure: no I/O, easy to test.
export function chooseLoginSlot({ slot, accountId, owner, candidates, allowed }) {
  const same = candidates
    .filter(c => c.id !== slot && c.accountId === accountId && allowed(c.id, owner))
    .map(c => c.id)
    .sort((a, b) => Number(a.replace(/\D/g, "")) - Number(b.replace(/\D/g, "")));
  return same[0] || slot;
}
