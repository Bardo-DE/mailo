// The page's script: the newest downloads, and the color picked under the window.
// Points every download at the newest release's own file, so one click downloads it. Until
// GitHub answers, and when it does not, every link goes to the releases page.
"use strict";

const RELEASES = "https://github.com/Bardo-DE/mailo/releases";
const API = "https://api.github.com/repos/Bardo-DE/mailo/releases?per_page=20";

// What the big button offers each system. A Mac and a Windows app that nobody signed ask before
// they open the first time.
const SYSTEMS = {
  mac: {
    label: "Download for Mac",
    file: /\.dmg$/,
    needs: "M1 or newer",
    first: "The first time you open mailo, macOS will stop it. Go to System Settings › Privacy & Security and choose Open Anyway.",
  },
  windows: {
    label: "Download for Windows",
    file: /x86_64\.msi$/,
    needs: "Windows 10 or newer",
    first: "If Windows warns you about mailo, choose More info, then Run anyway.",
  },
  linux: { label: "Download for Linux", file: /x86_64\.flatpak$/, needs: "Flatpak" },
};

function system() {
  const agent = navigator.userAgent;
  // An iPad asks for the desktop page and calls itself a Mac; no Mac has a touch screen.
  if (/Android|iPhone|iPad|CrOS/.test(agent) || (/Mac/.test(agent) && navigator.maxTouchPoints > 1)) return null;
  if (/Mac/.test(agent)) return SYSTEMS.mac;
  if (/Windows/.test(agent)) return SYSTEMS.windows;
  return /Linux/.test(agent) ? SYSTEMS.linux : null;
}

const byId = (id) => document.getElementById(id);
const links = [...document.querySelectorAll("[data-file]")];
for (const link of links) link.href = RELEASES;

const here = system();
if (here) {
  byId("download-label").textContent = here.label;
  byId("note").textContent = `${here.needs} · `;
} else {
  byId("download").href = "#downloads";
}

async function newest() {
  const answer = await fetch(API, { headers: { Accept: "application/vnd.github+json" } });
  if (!answer.ok) throw new Error(`GitHub answered ${answer.status}`);
  const releases = await answer.json();
  // Newest first. A preview is offered only while there is no stable release.
  return releases.find((r) => !r.prerelease) ?? releases[0];
}

newest()
  .then((release) => {
    if (!release) return;
    const url = (file) => release.assets.find((a) => file.test(a.name))?.browser_download_url;
    for (const link of links) link.href = url(new RegExp(link.dataset.file)) ?? release.html_url;
    byId("version").textContent = release.name;
    const mine = here && url(here.file);
    if (!mine) return;
    byId("download").href = mine;
    byId("note").textContent = `${release.name} · ${here.needs} · `;
    byId("download").addEventListener("click", () => {
      if (!here.first) return;
      byId("first-open").textContent = here.first;
      byId("first-open").hidden = false;
    });
  })
  .catch((why) => console.warn("The newest release could not be looked up:", why));

// The color picked: the page's ground at once, the pictured window as soon as its picture is here.
const dark = matchMedia("(prefers-color-scheme: dark)");
const looks = byId("looks");
const shown = byId("window");
looks.hidden = false;
looks.querySelector(`[value="${dark.matches ? "harbour" : "orchard"}"]`).checked = true;
looks.addEventListener("change", async ({ target: { value } }) => {
  document.documentElement.dataset.look = value;
  const file = (scheme) => `looks/${value}-${scheme}.webp`;
  const next = new Image();
  next.src = file(dark.matches ? "dark" : "light");
  await next.decode().catch((why) => console.warn("The picture did not load:", why));
  if (looks.querySelector(":checked").value !== value) return;
  shown.querySelector("source").srcset = file("dark");
  shown.querySelector("img").src = file("light");
});
