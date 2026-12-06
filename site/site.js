// The memory bars grow once when they come into view; "Copy" buttons on the commands.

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

for (const button of document.querySelectorAll(".copy")) {
  button.addEventListener("click", async () => {
    // The commands without their "$ " prompts.
    const code = button.closest(".code").querySelector("code").cloneNode(true);
    code.querySelectorAll(".prompt").forEach((p) => p.remove());
    try {
      await navigator.clipboard.writeText(code.textContent.trim());
      button.textContent = "Copied";
      button.dataset.done = "";
    } catch {
      button.textContent = "Select and copy";
    }
    setTimeout(() => {
      button.textContent = "Copy";
      delete button.dataset.done;
    }, 2000);
  });
}
