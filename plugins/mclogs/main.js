"use strict";
// Share Log action: uploads the latest crash report (on crash card) or logs/latest.log to mclo.gs.
const MAX = 900000;
const T = {
  nolog: {
    ru: "В этой сборке пока нет логов. Запустите игру хотя бы раз.", en: "This instance has no logs yet. Launch the game once.",
    uk: "У цій збірці ще немає логів. Запустіть гру хоча б раз.", es: "Esta instancia aún no tiene logs. Inicia el juego una vez.",
    de: "Diese Instanz hat noch keine Logs. Starte das Spiel einmal.", it: "Questa istanza non ha ancora log. Avvia il gioco una volta.",
    fr: "Cette instance n'a pas encore de logs. Lancez le jeu une fois.", pl: "Ta instancja nie ma jeszcze logów. Uruchom grę choć raz.",
    tr: "Bu profilde henüz günlük yok. Oyunu bir kez başlatın.", pt: "Esta instância ainda não tem logs. Inicie o jogo uma vez.",
  },
  empty: {
    ru: "Лог пуст", en: "The log is empty", uk: "Лог порожній", es: "El log está vacío", de: "Das Log ist leer",
    it: "Il log è vuoto", fr: "Le log est vide", pl: "Log jest pusty", tr: "Günlük boş", pt: "O log está vazio",
  },
};
const tr = (k) => T[k][lane.lang] || T[k].en;

async function newestCrash(inst) {
  const all = await lane.files.list(inst, "crash-reports").catch(() => []);
  const c = all.filter((f) => !f.dir && f.name.endsWith(".txt")).sort((a, b) => b.name.localeCompare(a.name))[0];
  return c ? `crash-reports/${c.name}` : null;
}

async function pick(inst, place) {
  if (place === "crash") {
    const c = await newestCrash(inst);
    if (c) return c;
  }
  const logs = await lane.files.list(inst, "logs").catch(() => []);
  if (logs.some((f) => f.name === "latest.log")) return "logs/latest.log";
  return newestCrash(inst);
}

lane.action("share", async ({ instance, place }) => {
  const path = await pick(instance, place);
  if (!path) throw new Error(tr("nolog"));
  let text = await lane.files.read(instance, path);
  if (!text.trim()) throw new Error(tr("empty"));
  if (text.length > MAX) text = text.slice(-MAX);
  const r = await lane.fetch("https://api.mclo.gs/1/log", {
    method: "POST",
    headers: { "Content-Type": "application/x-www-form-urlencoded" },
    body: "content=" + encodeURIComponent(text),
  });
  const j = r.json();
  if (!j.success) throw new Error(j.error || `mclo.gs: ${r.status}`);
  return { copy: j.url, open: j.url };
});
