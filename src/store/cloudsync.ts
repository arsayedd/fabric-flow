/**
 * ربط الدفتر المحلي بالسيرفر.
 *
 * حاجتين:
 *   ١) `hydrate()` — قبل ما النظام يفتح: بنسأل السيرفر «مين داخل؟» وبنحدّث
 *      الكاش (الحساب، المصانع، دفتر المصنع المطلوب). بعدها `boot()` في
 *      `context.tsx` بيقرا من الجهاز زي ما كان بيعمل بالظبط — فكل منطق
 *      الفتح والصاب دومين والصلاحيات اللي اتعمل قبل كده شغّال من غير تعديل.
 *   ٢) `useCloudSync()` — وهو شغّال: كل تعديل بيتبعت للسيرفر، وكل شوية
 *      بنشوف لو جهاز تاني عدّل حاجة.
 */
import { useEffect, useRef } from "react";
import { toast } from "sonner";
import { api, ApiError, clearSync, cloudDisabled, markCloud, merge3, OfflineError, readSync, writeSync } from "@/lib/cloud";
import {
  dbKeyOf,
  loadAccounts,
  loadCurrent,
  loadWorkspaces,
  saveAccounts,
  saveCurrent,
  saveWorkspaces,
  tenantSlug,
  type UserAccount,
  type Workspace,
} from "./account";
import type { Db } from "./types";

export type Me = { account: UserAccount; workspaces: Workspace[] };
type MeOrNobody = { account: UserAccount | null; workspaces: Workspace[] };
type BookRes = { version: number; data: Db };

const SESSION_KEY = "factory-ledger.session";

/* ── الكاش ─────────────────────────────────────────────── */

function cacheBook(factoryId: string, data: Db, version: number) {
  localStorage.setItem(dbKeyOf(factoryId), JSON.stringify(data));
  writeSync(factoryId, { version, dirty: false });
}

/** يجيب دفتر مصنع من السيرفر للجهاز — إلا لو فيه تعديلات محلية لسه ماتبعتتش */
export async function pullBook(factoryId: string): Promise<void> {
  const meta = readSync(factoryId);
  const hasLocal = !!localStorage.getItem(dbKeyOf(factoryId));
  if (meta?.dirty && hasLocal) return; // المزامنة هتبعته وتدمج
  if (meta && hasLocal) {
    const v = await api<{ version: number }>("GET", `/books/${factoryId}/version`);
    if (v.version === meta.version) return;
  }
  const res = await api<BookRes>("GET", `/books/${factoryId}`);
  cacheBook(factoryId, res.data, res.version);
}

/** السيرفر بيقول مين الداخل: نحدّث الحسابات والمصانع على الجهاز */
export function adoptMe(me: Me): Workspace[] {
  const accounts = loadAccounts().filter((a) => a.id !== me.account.id && a.email !== me.account.email);
  saveAccounts([...accounts, { ...me.account, cloud: true }]);

  const before = loadWorkspaces();
  const ids = new Set(me.workspaces.map((w) => w.factoryId));
  // مصانع سحابة اتشالت صلاحيتنا عليها: نمسح الكاش بتاعها من الجهاز
  for (const w of before) {
    if (w.cloud && !ids.has(w.factoryId)) {
      localStorage.removeItem(dbKeyOf(w.factoryId));
      clearSync(w.factoryId);
    }
  }
  const local = before.filter((w) => !w.cloud && !ids.has(w.factoryId));
  const cloud = me.workspaces.map((w) => ({
    ...w,
    dbKey: dbKeyOf(w.factoryId),
    cloud: true,
    lastAccessAt: before.find((b) => b.factoryId === w.factoryId)?.lastAccessAt ?? null,
  }));
  const rows = [...cloud, ...local];
  saveWorkspaces(rows);

  const current = loadCurrent();
  if (current.userId !== me.account.id) {
    saveCurrent({ userId: me.account.id, factoryId: cloud.length === 1 ? cloud[0].factoryId : null, remember: current.remember });
    localStorage.removeItem(SESSION_KEY);
  } else if (current.factoryId && before.some((w) => w.cloud && w.factoryId === current.factoryId) && !ids.has(current.factoryId)) {
    saveCurrent({ ...current, factoryId: null });
    localStorage.removeItem(SESSION_KEY);
  }
  return rows;
}

/**
 * الجلسة انتهت أو الحساب خرج: نشيل الحساب ومصانعه من الجهاز.
 * الدفتر اللي فيه تعديلات لسه ماوصلتش بيفضل — أول ما يدخل تاني بيتبعت.
 */
export function dropCloud() {
  const accounts = loadAccounts();
  const cloudIds = new Set(accounts.filter((a) => a.cloud).map((a) => a.id));
  saveAccounts(accounts.filter((a) => !a.cloud));
  const spaces = loadWorkspaces();
  for (const w of spaces.filter((x) => x.cloud)) {
    if (!readSync(w.factoryId)?.dirty) {
      localStorage.removeItem(dbKeyOf(w.factoryId));
      clearSync(w.factoryId);
    }
  }
  saveWorkspaces(spaces.filter((w) => !w.cloud));
  const current = loadCurrent();
  const onCloud = spaces.some((w) => w.cloud && w.factoryId === current.factoryId);
  if ((current.userId && cloudIds.has(current.userId)) || onCloud) {
    saveCurrent({ userId: null, factoryId: null, remember: current.remember });
    localStorage.removeItem(SESSION_KEY);
  }
}

/** المصنع اللي العنوان أو آخر اختيار بيطلبه */
function target(rows: Workspace[]): Workspace | null {
  const slug = typeof location === "undefined" ? null : tenantSlug(location.hostname);
  const wanted = typeof location === "undefined" ? null : new URLSearchParams(location.search).get("factory");
  const current = loadCurrent();
  return (
    (slug && rows.find((w) => w.subdomain === slug)) ||
    (wanted && rows.find((w) => w.subdomain === wanted || w.factoryId === wanted)) ||
    rows.find((w) => w.factoryId === current.factoryId) ||
    null
  );
}

/**
 * قبل أول رندر. مابيرميش أبدًا: لو السيرفر مش واصل، النظام يفتح من الكاش.
 */
export async function hydrate(): Promise<void> {
  if (cloudDisabled) return;
  let me: Me;
  try {
    const res = await api<MeOrNobody>("GET", "/auth/me");
    markCloud(true);
    if (!res.account) {
      dropCloud();
      return;
    }
    me = res as Me;
  } catch (e) {
    if (e instanceof ApiError && e.status === 401) {
      markCloud(true);
      dropCloud();
    } else if (e instanceof OfflineError) {
      markCloud(!import.meta.env.DEV);
    }
    return;
  }
  const rows = adoptMe(me);
  const t = target(rows);
  if (t?.cloud) await pullBook(t.factoryId).catch(() => {});
}

/* ── المزامنة وهو شغّال ────────────────────────────────── */

const PUSH_DELAY = 800;
const POLL_EVERY = 15_000;

/**
 * `book`: الدفتر المفتوح. `apply`: يحط دفتر جاي من السيرفر في الحالة من غير
 * ما يتسجل كتعديل جديد.
 */
export function useCloudSync(
  workspace: Workspace | null,
  data: Db,
  apply: (data: Db) => void,
  onLost: () => void,
) {
  const fid = workspace?.cloud && data.factory?.id === workspace.factoryId ? workspace.factoryId : null;
  const s = useRef({
    fid: null as string | null,
    base: null as Db | null, // آخر نسخة متأكدين إنها هي اللي على السيرفر
    version: 0,
    latest: null as Db | null,
    applied: null as Db | null, // آخر دفتر حطّيناه إحنا من السيرفر
    inflight: false,
    timer: 0 as unknown as ReturnType<typeof setTimeout>,
    warned: false,
  });

  /* المصنع اتغيّر: نبدأ من حالته على الجهاز */
  if (s.current.fid !== fid) {
    clearTimeout(s.current.timer);
    const meta = fid ? readSync(fid) : null;
    s.current = {
      ...s.current,
      fid,
      version: meta?.version ?? 0,
      base: meta && !meta.dirty ? data : null,
      latest: data,
      applied: data,
      inflight: false,
    };
  }
  s.current.latest = data;

  const adopt = (server: Db, version: number) => {
    const st = s.current;
    const mine = st.latest!;
    const merged = merge3(st.base as never, mine as never, server as never) as Db;
    st.base = server;
    st.version = version;
    const dirty = !sameRef(merged, server);
    if (st.fid) writeSync(st.fid, { version, dirty });
    st.applied = merged;
    st.latest = merged;
    apply(merged);
    return dirty;
  };

  const push = async () => {
    const st = s.current;
    if (!st.fid || st.inflight) return;
    const sending = st.latest!;
    const fidNow = st.fid;
    st.inflight = true;
    try {
      const res = await api<{ version: number; data?: Db }>("PUT", `/books/${fidNow}`, { baseVersion: st.version, data: sending });
      if (s.current.fid !== fidNow) return;
      st.warned = false;
      if (res.data) {
        // السيرفر رجّع خانات الصلاحيات زي ما كانت (مش صاحب المصنع): ناخد
        // نسخته، وأي تعديل حصل وإحنا مستنيين الرد بيتدمج فوقها
        st.base = sending;
        if (adopt(res.data, res.version)) schedule();
      } else {
        st.version = res.version;
        st.base = sending;
        const dirty = st.latest !== sending;
        writeSync(fidNow, { version: st.version, dirty });
        if (dirty) schedule();
      }
    } catch (e) {
      if (s.current.fid !== fidNow) return;
      if (e instanceof ApiError && e.status === 409) {
        const body = e.body as unknown as BookRes;
        if (adopt(body.data, body.version)) schedule(0);
      } else if (e instanceof ApiError && (e.status === 401 || e.status === 403)) {
        onLost();
      } else {
        if (!st.warned) toast.warning("مش قادر أوصل للسيرفر — التعديلات محفوظة على الجهاز وهتتبعت أول ما النت يرجع.");
        st.warned = true;
        schedule(10_000);
      }
    } finally {
      st.inflight = false;
    }
  };

  const schedule = (ms = PUSH_DELAY) => {
    clearTimeout(s.current.timer);
    s.current.timer = setTimeout(() => void push(), ms);
  };

  /* أي تعديل محلي → يتعلّم dirty ويتبعت */
  useEffect(() => {
    const st = s.current;
    if (!fid || data === st.applied) return;
    writeSync(fid, { version: st.version, dirty: true });
    schedule();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [data, fid]);

  /* أول ما المصنع يفتح: لو فيه تعديلات قديمة ماتبعتتش، نبعتها */
  useEffect(() => {
    if (fid && readSync(fid)?.dirty) schedule(0);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fid]);

  /* كل ١٥ ثانية (والتاب قدّامك): فيه نسخة أجدد من جهاز تاني؟ */
  useEffect(() => {
    if (!fid) return;
    const tick = async () => {
      const st = s.current;
      if (document.hidden || st.inflight || st.fid !== fid) return;
      // (بعد أي await بنقرا s.current تاني — المصنع ممكن يكون اتغيّر)
      if (readSync(fid)?.dirty) return;
      try {
        const v = await api<{ version: number }>("GET", `/books/${fid}/version`);
        if (v.version <= s.current.version || s.current.fid !== fid) return;
        const res = await api<BookRes>("GET", `/books/${fid}`);
        if (s.current.fid !== fid || s.current.inflight || readSync(fid)?.dirty) return;
        if (adopt(res.data, res.version)) schedule(0);
      } catch (e) {
        if (e instanceof ApiError && (e.status === 401 || e.status === 403)) onLost();
        else if (!(e instanceof OfflineError)) console.warn(e);
      }
    };
    const id = setInterval(tick, POLL_EVERY);
    const onVisible = () => !document.hidden && void tick();
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      clearInterval(id);
      document.removeEventListener("visibilitychange", onVisible);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fid]);

  /* قفل التاب وفيه حاجة لسه: نحاول نبعتها */
  useEffect(() => {
    const flush = () => {
      const st = s.current;
      if (st.fid && readSync(st.fid)?.dirty && !st.inflight) void push();
    };
    window.addEventListener("pagehide", flush);
    return () => window.removeEventListener("pagehide", flush);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
}

function sameRef(a: unknown, b: unknown) {
  return a === b || JSON.stringify(a) === JSON.stringify(b);
}
