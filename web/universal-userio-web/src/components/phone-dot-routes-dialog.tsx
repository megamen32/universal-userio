import { useCallback, useEffect, useState } from "react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import {
  normalizePhoneDotRoutes,
  phoneDotRoutesValidationError,
  routeErrorText,
  updatableDotNames,
  type PhoneDotRoute,
  type PhoneDotRoutesSnapshot,
} from "../phone-dot-routes"

const emptySnapshot: PhoneDotRoutesSnapshot = {
  configured: false,
  routes: [],
  registered_dots: [],
  primary_dot: null,
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  let response: Response
  try {
    response = await fetch(path, {
      credentials: "same-origin", ...init,
      headers: { "Content-Type": "application/json", ...init?.headers },
    })
  } catch (reason) {
    if (reason instanceof TypeError) {
      throw new Error("Не удалось связаться с UserIO. Проверьте соединение и повторите.")
    }
    throw reason
  }
  const payload = await response.json().catch(() => ({}))
  if (!response.ok) throw new Error(payload.error || `HTTP ${response.status}`)
  return payload as T
}

export function PhoneDotRoutesDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [snapshot, setSnapshot] = useState<PhoneDotRoutesSnapshot>(emptySnapshot)
  const [draft, setDraft] = useState<PhoneDotRoute[]>([])
  const [loaded, setLoaded] = useState(false)
  const [loading, setLoading] = useState(false)
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState("")
  const [notice, setNotice] = useState("")

  const load = useCallback(async () => {
    setLoading(true); setLoaded(false); setError(""); setNotice("")
    try {
      const value = normalizePhoneDotRoutes(await request<unknown>("/v1/phone/dot-routes"))
      setSnapshot(value)
      setDraft(value.routes)
      setLoaded(true)
    } catch (reason) {
      setError(routeErrorText((reason as Error).message))
    } finally { setLoading(false) }
  }, [])

  useEffect(() => {
    if (open) void load()
  }, [open, load])

  if (!open) return null

  const validationError = phoneDotRoutesValidationError(draft, snapshot)
  const dotNames = updatableDotNames(snapshot)

  const changeRow = (index: number, patch: Partial<PhoneDotRoute>) => {
    setNotice("")
    setDraft(current => current.map((row, rowIndex) => rowIndex === index ? { ...row, ...patch } : row))
  }

  const save = async () => {
    if (validationError) return
    setSaving(true); setError(""); setNotice("")
    try {
      const value = normalizePhoneDotRoutes(await request<unknown>("/v1/phone/dot-routes", {
        method: "POST",
        body: JSON.stringify({ routes: draft }),
      }))
      setSnapshot(value)
      setDraft(value.routes)
      setNotice("Маршруты сохранены. Следующий входящий звонок уже использует новую привязку.")
    } catch (reason) {
      setError(routeErrorText((reason as Error).message))
    } finally { setSaving(false) }
  }

  return <div className="fixed inset-0 z-[70] grid place-items-start bg-black/60 p-2 sm:place-items-center sm:p-4" onMouseDown={event => { if (event.target === event.currentTarget) onClose() }}>
    <section role="dialog" aria-modal="true" aria-labelledby="phone-dot-routes-title" className="flex max-h-[calc(100svh-1rem)] min-h-0 w-full max-w-2xl flex-col overflow-hidden rounded-2xl border bg-background p-4 shadow-2xl sm:max-h-[90svh] sm:p-5">
      <header className="shrink-0">
        <h2 id="phone-dot-routes-title" className="text-lg font-semibold">Маршруты звонков Dot</h2>
        <p className="mt-1 text-sm text-muted-foreground">Входящие с указанного номера переводятся на выбранный зарегистрированный Dot. Основной номер и остальные вызывающие сохраняют прежнее поведение.</p>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain touch-pan-y">
      {loading ? <p className="py-8 text-sm text-muted-foreground">Загружаю привязки…</p> : !loaded ? <div className="mt-4 space-y-3 rounded-xl border border-destructive/40 p-4">
        <p className="text-sm font-medium">Не удалось загрузить привязки</p>
        <p role="alert" className="text-sm text-destructive">{error}</p>
        <p className="text-sm text-muted-foreground">Сохранение заблокировано, чтобы не перезаписать существующую конфигурацию.</p>
        <Button variant="outline" onClick={() => void load()}>Повторить</Button>
      </div> : <div className="mt-4 space-y-4">
        {!snapshot.configured && <p role="status" className="rounded-xl border border-destructive/40 p-3 text-sm">Привязки не включены на сервере: приватный файл конфигурации не задан. Изменения недоступны.</p>}
        <p className="rounded-xl border p-3 text-xs text-muted-foreground">
          Номер хранится как канонические цифры международного формата без <code>+</code> и пробелов. Повтор номера и повтор Dot не допускаются; основной Dot не выбирается. Один Dot обслуживает один номер.
        </p>
        {draft.length === 0 && <p className="text-sm text-muted-foreground">Привязок нет. Добавьте номер и Dot.</p>}
        {draft.map((route, index) => <div key={index} className="grid gap-2 rounded-xl border p-3 sm:grid-cols-[1fr_1fr_auto] sm:items-end">
          <label className="space-y-1 text-sm"><span className="block text-xs text-muted-foreground">Номер вызывающего</span><Input value={route.caller} inputMode="numeric" autoComplete="off" placeholder="только цифры" disabled={!snapshot.configured || saving} onChange={event => changeRow(index, { caller: event.target.value.trim() })} /></label>
          <label className="space-y-1 text-sm"><span className="block text-xs text-muted-foreground">Dot</span><select className="h-9 w-full rounded-md border bg-background px-2 text-sm" value={route.dot} disabled={!snapshot.configured || saving} onChange={event => changeRow(index, { dot: event.target.value })}><option value="">Выберите Dot</option>{dotNames.map(name => <option key={name} value={name}>{name}</option>)}{route.dot && !dotNames.includes(route.dot) && <option value={route.dot}>{route.dot}</option>}</select></label>
          <Button variant="outline" size="sm" disabled={!snapshot.configured || saving} onClick={() => { setNotice(""); setDraft(current => current.filter((_, rowIndex) => rowIndex !== index)) }}>Убрать</Button>
        </div>)}
        <Button variant="outline" size="sm" disabled={!snapshot.configured || saving} onClick={() => { setNotice(""); setDraft(current => [...current, { caller: "", dot: dotNames[0] || "" }]) }}>Добавить привязку</Button>
        {snapshot.primary_dot && <p className="text-xs text-muted-foreground">Основной Dot: <strong>{snapshot.primary_dot}</strong> — меняется штатным переключателем, здесь недоступен.</p>}
        {validationError && <p role="alert" className="rounded-lg bg-destructive/10 px-3 py-2 text-sm text-destructive">{validationError}</p>}
        {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
        {notice && <p role="status" className="text-sm text-muted-foreground">{notice}</p>}
      </div>}
      </div>
      {loaded && <footer className="flex shrink-0 flex-wrap justify-end gap-2 border-t bg-background pt-3">
        <Button variant="outline" onClick={onClose}>Закрыть</Button>
        <Button disabled={loading || saving || !snapshot.configured || Boolean(validationError)} onClick={() => void save()}>{saving ? "Сохраняю…" : "Сохранить"}</Button>
      </footer>}
    </section>
  </div>
}
