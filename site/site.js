// The memory bars grow once when they come into view; "Copy" buttons on the commands;
// the language menu; the plugin catalog's current list; the visit counter.

const bars = document.querySelector(".bars");
if (bars) {
  if ("IntersectionObserver" in window) {
    const seen = new IntersectionObserver((entries) => {
      if (entries.some((e) => e.isIntersecting)) {
        bars.classList.add("shown");
        seen.disconnect();
      }
    }, { threshold: 0.4 });
    seen.observe(bars);
  } else {
    bars.classList.add("shown");
  }
}

// The copy buttons' words in the page's language.
const WORDS = {
  en: ["Copy", "Copied", "Select and copy"],
  pl: ["Kopiuj", "Skopiowano", "Zaznacz i skopiuj"],
  de: ["Kopieren", "Kopiert", "Markieren und kopieren"],
  es: ["Copiar", "Copiado", "Selecciona y copia"],
  lt: ["Kopijuoti", "Nukopijuota", "Pažymėkite ir nukopijuokite"],
  lv: ["Kopēt", "Nokopēts", "Atlasiet un kopējiet"],
  et: ["Kopeeri", "Kopeeritud", "Vali ja kopeeri"],
  nb: ["Kopier", "Kopiert", "Merk og kopier"],
  fr: ["Copier", "Copié", "Sélectionnez et copiez"],
};
const [COPY, COPIED, BY_HAND] = WORDS[document.documentElement.lang] || WORDS.en;

// A language chosen in the menu stays: no redirect to the browser's language after it.
for (const link of document.querySelectorAll(".lang a[data-lang]")) {
  link.addEventListener("click", () => {
    try {
      localStorage.setItem("jantar-lang", link.dataset.lang);
    } catch {
      // Storage off: the redirect may happen again, nothing else breaks.
    }
  });
}

// A click outside the open language menu closes it.
document.addEventListener("click", (e) => {
  const open = document.querySelector(".lang[open]");
  if (open && !open.contains(e.target)) open.removeAttribute("open");
});

for (const button of document.querySelectorAll(".copy")) {
  button.textContent = COPY;
  button.addEventListener("click", async () => {
    // The commands without their "$ " prompts.
    const code = button.closest(".code").querySelector("code").cloneNode(true);
    code.querySelectorAll(".prompt").forEach((p) => p.remove());
    try {
      await navigator.clipboard.writeText(code.textContent.trim());
      button.textContent = COPIED;
      button.dataset.done = "";
    } catch {
      button.textContent = BY_HAND;
    }
    setTimeout(() => {
      button.textContent = COPY;
      delete button.dataset.done;
    }, 2000);
  });
}

// The plugin catalog: the list in the page is a snapshot; the signed index this site publishes
// is the current one, with every plugin's title and description in the page's language.
const catalog = document.querySelector("[data-catalog]");
const here = document.currentScript && document.currentScript.src;
if (catalog && here && "fetch" in window) {
  const lang = document.documentElement.lang;
  const say = (texts) => (texts && (texts[lang] || texts.en)) || "";
  fetch(new URL("plugins/index.json", here))
    .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
    .then((index) => {
      const plugins = (index.plugins || []).slice().sort((a, b) => say(a.title).localeCompare(say(b.title), lang));
      if (!plugins.length) return;
      // Labels in the page's language (translated with the page), by name.
      const label = (name) => {
        const li = document.querySelector(`[data-catalog-labels] [data-label="${name}"]`);
        return li ? li.textContent : name;
      };
      // Two sections, panel and desktop then amber, each under its categories' headings;
      // the order of jantar-config's Category, an unknown category under Other.
      const categories = ["remote", "system", "information", "tools", "media", "fun", "images", "documents", "other"];
      const sections = [
        ["desktop", (p) => (p.places || []).some((x) => ["panel", "desktop", "screensaver"].includes(x))],
        ["amber", (p) => (p.places || []).includes("amber")],
      ];
      const list = document.createElement("div");
      list.className = "catalog";
      for (const [section, holds] of sections) {
        const mine = plugins.filter(holds);
        if (!mine.length) continue;
        const heading = document.createElement("h3");
        heading.textContent = label(section);
        list.append(heading);
        for (const category of categories) {
          const group = mine.filter((p) => (categories.includes(p.category) ? p.category : "other") === category);
          if (!group.length) continue;
          const name = document.createElement("h4");
          name.textContent = label(category);
          const items = document.createElement("ul");
          items.className = "catalog-list";
          for (const plugin of group) {
            const item = document.createElement("li");
            const title = document.createElement("strong");
            title.textContent = say(plugin.title) || plugin.name;
            const code = document.createElement("code");
            code.textContent = `${plugin.name} ${plugin.version}`;
            const text = document.createElement("p");
            text.textContent = say(plugin.description);
            item.append(title, code, text);
            items.append(item);
          }
          list.append(name, items);
        }
      }
      catalog.replaceWith(list);
    })
    .catch(() => {
      // No index (a local copy of the site, or offline): the snapshot stays.
    });
}

// Visit statistics (GoatCounter, no cookies): only on the published site, never on a local copy.
if (location.hostname === "spidero.github.io") {
  const counter = document.createElement("script");
  counter.async = true;
  counter.dataset.goatcounter = "https://jantar.goatcounter.com/count";
  counter.src = "https://gc.zgo.at/count.js";
  document.head.append(counter);
}
