document.getElementById("press").addEventListener("click", () => {
  fetch("/press", { method: "POST" });
});

// The firmware owns the list of patterns, so new ones show up without editing this page.
const select = document.getElementById("pattern");
fetch("/patterns")
  .then((r) => r.json())
  .then(async (names) => {
    for (const name of names) {
      select.add(new Option(name, name));
    }
    // Show what the strip is actually running, not just the first entry.
    select.value = await (await fetch("/pattern")).text();
    select.disabled = false;
  });

select.addEventListener("change", () => {
  fetch("/pattern/" + encodeURIComponent(select.value), { method: "POST" });
});
