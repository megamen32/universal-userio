const statusLabels = {
  idle: 'Ожидает начала входа',
  waiting: 'Ожидает сканирования QR-кода',
  connecting: 'Выполняется вход',
  connected: 'Аккаунт подключён',
  'connected-unregistered': 'Вход есть, аккаунт не сохранён',
  'code-required': 'Нужен код Telegram',
  'password-required': 'Нужен облачный пароль Telegram',
  error: 'Вход не завершён',
};

function accountSuffix(accountId) {
  const value = String(accountId || '').replace(/^telegram:/, '');
  return value ? value.slice(-5) : '';
}

function slotNumber(slotId) {
  return /^account-(\d+)$/.exec(String(slotId || ''))?.[1] || '';
}

export function telegramAccountCard(session, account = null) {
  const revoked = session.sync === 'relogin-required';
  const missing = session.status === 'reconnect-required' || session.sync === 'missing-session';
  const suffix = accountSuffix(session.accountId);
  const displayName = String(session.profileName || account?.display_name || session.name || '').trim();
  const title = displayName
    ? `${displayName} · Telegram${suffix ? ` · ${suffix}` : ''}`
    : suffix ? `Telegram · ${suffix}`
      : 'Подключение Telegram';
  const managed = account?.can_disconnect === true && !!session.accountId;
  const accountFound = !!account;
  const botDisconnected = session.isBot === true && (revoked || missing || session.status === 'relogin-required');

  return {
    title: session.profileNumber ? `ID ${session.profileNumber} · ${displayName}` : title,
    reconnect: (revoked || missing) && session.isBot !== true,
    status: botDisconnected ? 'Бот отключён · требуется восстановление' : missing ? 'Ошибка подключения · переподключите Telegram' : revoked ? 'Сессия отключена · Telegram отозвал вход'
      : statusLabels[session.status] || 'Проверяем состояние входа',
    note: botDisconnected
      ? 'Бот не входит через QR-код. Восстановление использует сохранённый токен; новый токен вводить не нужно.'
      : missing
      ? 'Для этого профиля нет сохранённого сеанса. Подключите тот же Telegram-аккаунт заново: его адрес и сохранённые переписки останутся прежними.'
      : revoked
      ? `${displayName ? 'Telegram отозвал эту сессию. Она не подключена; сохранённые переписки останутся в UserIO.' : 'Имя аккаунта не сохранено в UserIO. Telegram уже отозвал вход, поэтому проверить его не удалось. Сессия отключена; сохранённые переписки останутся в UserIO.'}`
      : session.sync === 'retrying'
        ? 'Синхронизация сообщений восстанавливается.'
        : session.sync
          ? `Синхронизация сообщений включена${session.syncChats ? ` · ${session.syncChats} диалогов` : ''}.`
          : '',
    sessionLabel: session.accountId ? `Постоянный ID: ${session.accountId}` : '',
    action: botDisconnected && session.canReconnectBot
      ? { kind: 'bot-reconnect', label: 'Восстановить бота', accountId: session.accountId }
      : managed
      ? { kind: 'profile', label: 'Отключить вход', accountId: session.accountId }
      : revoked && !accountFound
        ? { kind: 'revoked-slot', label: 'Убрать из UserIO', slot: session.id }
        : null,
  };
}
