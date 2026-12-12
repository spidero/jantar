// The memory bars grow once when they come into view; "Copy" buttons on the commands;
// the language menu.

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
