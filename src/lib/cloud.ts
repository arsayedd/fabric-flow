/**
 * الاتصال بسيرفر صنعة (Rust — `server/`).
 *
 * المتصفح بقى **كاش** للبيانات، مش مكانها. الحساب والمصانع والدفتر على
 * السيرفر، والجهاز بيحتفظ بنسخة عشان النظام يفتح على طول ويكمّل شغال لو
 * النت قطع. أي تعديل بيتبعت للسيرفر برقم النسخة اللي اتبنى عليها، ولو
 * جهاز تاني سبقه بندمج الاتنين (`merge3`) بدل ما واحد يمسح التاني.
 *
 * المصنع التجريبي والمصانع القديمة اللي على الجهاز بس بيفضلوا محليين زي
 * ما هم — `cloud` على الـWorkspace هي اللي بتفرّق.
 */

export const API_BASE = (import.meta.env.VITE_API_BASE as string | undefined)?.replace(/\/$/, "") || "/api";

/** السيرفر مقفول بقصد (`VITE_API_BASE=off`) — النظام يرجع محلي بالكامل */
export const cloudDisabled = API_BASE === "off";

/**
 * فيه سيرفر فعلًا ورا `/api`؟ بيتحدد مرة واحدة في `hydrate()` قبل أول رندر:
 * أي رد من السيرفر (حتى 401) = آه. 404 (مافيش سيرفر خالص — تطوير محلي أو
 * الاختبارات) = لأ، والنظام يشتغل محلي زي الأول. والنت المقطوع في نسخة
 * الإنتاج = آه برضه: التسجيل يقول «مفيش نت» بدل ما يعمل حساب على الجهاز
 * بس وصاحبه فاكره اتعمل.
 */
let present = false;
export const cloudOn = () => !cloudDisabled && present;
export function markCloud(on: boolean) {
  present = on;
}

export class ApiError extends Error {
  status: number;
  body: Record<string, unknown>;
  constructor(message: string, status: number, body: Record<string, unknown> = {}) {
    super(message);
    this.status = status;
    this.body = body;
  }
}

/** النت مش واصل للسيرفر خالص — غير «السيرفر رفض» */
export class OfflineError extends Error {
  constructor() {
    super("مفيش اتصال بالسيرفر دلوقتي — اتأكد من النت وجرّب تاني.");
  }
}

export async function api<T = Record<string, unknown>>(method: string, path: string, body?: unknown): Promise<T> {
  if (cloudDisabled) throw new OfflineError();
  let res: Response;
  try {
    res = await fetch(`${API_BASE}${path}`, {
      method,
      credentials: "include",
      cache: "no-store",
      headers: body === undefined ? {} : { "content-type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    throw new OfflineError();
  }
  /*
   * مافيش سيرفر ورا `/api` (سيرفر التطوير بيرجّع الـindex لأي مسار):
   * الرد مش JSON. نعامله زي 404 — «مافيش API» — مش زي نجاح فاضي.
   */
  if (res.ok && !(res.headers.get("content-type") ?? "").includes("application/json")) {
    throw new ApiError("مافيش سيرفر.", 404);
  }
  let json: Record<string, unknown> = {};
  try {
    json = await res.json();
  } catch {
    /* 502 من نجينكس مثلًا — مالوش body */
  }
  if (!res.ok) {
    if (res.status >= 502 && res.status <= 504) throw new OfflineError();
    throw new ApiError((json.error as string) || "حصلت مشكلة — جرّب تاني.", res.status, json);
  }
  return json as T;
}

/* ── حالة المزامنة لكل مصنع على الجهاز ─────────────────── */

/**
 * `version`: آخر نسخة من السيرفر الدفتر المحلي مبني عليها.
 * `dirty`: فيه تعديلات على الجهاز لسه ماوصلتش السيرفر (مثلًا النت قطع
 * والتاب اتقفل). وقتها مابنكتبش فوق الدفتر المحلي من السيرفر — بندمج.
 */
export type SyncMeta = { version: number; dirty: boolean };

const metaKey = (factoryId: string) => `sanaa.sync.${factoryId}`;

export function readSync(factoryId: string): SyncMeta | null {
  try {
    const raw = localStorage.getItem(metaKey(factoryId));
    return raw ? (JSON.parse(raw) as SyncMeta) : null;
  } catch {
    return null;
  }
}

export function writeSync(factoryId: string, meta: SyncMeta) {
  localStorage.setItem(metaKey(factoryId), JSON.stringify(meta));
}

export function clearSync(factoryId: string) {
  localStorage.removeItem(metaKey(factoryId));
}

/* ── الدمج ─────────────────────────────────────────────── */

type Rec = { id?: unknown } & Record<string, unknown>;
type Obj = Record<string, unknown>;

const same = (a: unknown, b: unknown) => a === b || JSON.stringify(a) === JSON.stringify(b);

const isIdList = (v: unknown): v is Rec[] =>
  Array.isArray(v) && v.every((r) => r && typeof r === "object" && typeof (r as Rec).id === "string");

/**
 * دمج قائمة سجلات بالـid.
 *
 * لكل سجل: لو أنا ماغيّرتوش من الأساس → ناخد نسختهم (بما فيها لو مسحوه).
 * لو هم ماغيّروهوش → ناخد نسختي. لو الاتنين غيّروه → نسختي، لأنها آخر
 * حاجة المستخدم اللي قدّام الشاشة شافها. ولو حد مسح والتاني عدّل،
 * التعديل بيكسب — مسح شغل حد من غير ما يعرف أوحش من سجل زيادة.
 */
function mergeList(base: Rec[] | null, mine: Rec[], theirs: Rec[]): Rec[] {
  const B = new Map((base ?? []).map((r) => [r.id as string, r]));
  const M = new Map(mine.map((r) => [r.id as string, r]));
  const T = new Map(theirs.map((r) => [r.id as string, r]));
  const pick = (id: string): Rec | undefined => {
    const b = B.get(id);
    const m = M.get(id);
    const t = T.get(id);
    if (!base) return m ?? t; // مافيش أساس: اتحاد، ونسختي بتكسب
    if (same(m, b)) return t;
    if (same(t, b)) return m;
    if (!m) return t;
    return m;
  };
  const out: Rec[] = [];
  const seen = new Set<string>();
  // الجديد عندي الأول — القوائم هنا بتحط الجديد فوق
  for (const r of mine) {
    const id = r.id as string;
    if (!B.has(id) && !T.has(id)) {
      out.push(r);
      seen.add(id);
    }
  }
  for (const r of theirs) {
    const id = r.id as string;
    if (seen.has(id)) continue;
    const v = pick(id);
    if (v) out.push(v);
    seen.add(id);
  }
  for (const r of mine) {
    const id = r.id as string;
    if (seen.has(id)) continue;
    const v = pick(id);
    if (v) out.push(v);
    seen.add(id);
  }
  return out;
}

/** دمج دفترين اتعدّلوا من نفس الأساس — كل مجموعة لوحدها، وكل سجل لوحده */
export function merge3<T extends Obj>(base: T | null, mine: T, theirs: T): T {
  const out: Obj = {};
  const keys = new Set([...Object.keys(theirs), ...Object.keys(mine)]);
  for (const k of keys) {
    const b = base ? base[k] : undefined;
    const m = mine[k];
    const t = theirs[k];
    if (isIdList(m) && isIdList(t) && (b === undefined || isIdList(b))) {
      out[k] = mergeList(base ? ((b as Rec[]) ?? []) : null, m, t);
    } else if (base && same(m, b)) {
      out[k] = t;
    } else if (m === undefined) {
      out[k] = t;
    } else {
      out[k] = m;
    }
  }
  if (Array.isArray(out.auditLog)) out.auditLog = (out.auditLog as unknown[]).slice(0, 400);
  return out as T;
}
