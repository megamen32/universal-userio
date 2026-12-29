export async function withTimeout(operation, label, timeoutMs, cancel) {
  let timer;
  const pending = Promise.resolve().then(operation);
  try {
    return await Promise.race([
      pending,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(`telegram_sync_timeout:${label}`)), timeoutMs);
      }),
    ]);
  } catch (error) {
    if (String(error?.message || error).startsWith(`telegram_sync_timeout:${label}`) && cancel) {
      await cancel();
      await pending.catch(() => {});
    }
    throw error;
  } finally {
    clearTimeout(timer);
  }
}
