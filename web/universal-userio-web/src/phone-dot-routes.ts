export type PhoneDotRoute = { caller: string; dot: string }

export type PhoneDotRoutesSnapshot = {
  configured: boolean
  routes: PhoneDotRoute[]
  registered_dots: string[]
  primary_dot: string | null
}

export const validPhoneDotCaller = (value: string): boolean =>
  /^[1-9][0-9]{7,14}$/.test(value) && !(value.length === 11 && value.startsWith("8"))

export const normalizePhoneDotRoutes = (value: unknown): PhoneDotRoutesSnapshot => {
  const source = value && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown> : {}
  const routes = Array.isArray(source.routes) ? source.routes.flatMap((item) => {
    if (!item || typeof item !== "object" || Array.isArray(item)) return []
    const row = item as Record<string, unknown>
    if (typeof row.caller !== "string" || typeof row.dot !== "string") return []
    return [{ caller: row.caller, dot: row.dot }]
  }) : []
  const registered = Array.isArray(source.registered_dots)
    ? [...new Set(source.registered_dots.filter((item): item is string => typeof item === "string" && item.length > 0))]
    : []
  return {
    configured: source.configured === true,
    routes,
    registered_dots: registered,
    primary_dot: typeof source.primary_dot === "string" && source.primary_dot ? source.primary_dot : null,
  }
}

export const phoneDotRoutesValidationError = (
  routes: PhoneDotRoute[],
  snapshot: PhoneDotRoutesSnapshot,
): string | null => {
  if (!snapshot.configured) return "Сохранение привязок не включено на сервере"
  const callers = new Set<string>()
  const names = new Set<string>()
  for (const [index, route] of routes.entries()) {
    const row = index + 1
    if (!validPhoneDotCaller(route.caller)) {
      return `Строка ${row}: номер должен состоять только из цифр в международном формате, без + и пробелов`
    }
    if (callers.has(route.caller)) return `Строка ${row}: этот номер уже указан`
    if (!route.dot) return `Строка ${row}: выберите Dot`
    if (route.dot === "on") return `Строка ${row}: псевдоним on недопустим`
    if (!snapshot.registered_dots.includes(route.dot)) return `Строка ${row}: выберите зарегистрированный Dot`
    if (snapshot.primary_dot && route.dot === snapshot.primary_dot) {
      return `Строка ${row}: основной Dot уже обслуживает основной номер`
    }
    if (names.has(route.dot)) return `Строка ${row}: этот Dot уже привязан к другому номеру`
    callers.add(route.caller)
    names.add(route.dot)
  }
  return null
}

export const updatableDotNames = (snapshot: PhoneDotRoutesSnapshot): string[] =>
  snapshot.registered_dots.filter(name => name !== "on" && name !== snapshot.primary_dot)

export const routeErrorText = (code: string): string => ({
  phone_dot_routes_invalid: "Проверьте номера и выбранные Dot. Настройки не изменены.",
  phone_dot_map_unconfigured: "Привязки не включены на сервере: не задан файл приватной конфигурации.",
  phone_dot_map_unavailable: "Файл приватной конфигурации недоступен или повреждён. Настройки не изменены.",
  "owner required": "Раздел доступен только владельцу.",
}[code] || code || "Не удалось сохранить настройки")
