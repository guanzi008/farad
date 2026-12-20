"""Decentralized Farad Community Catalog v1 (`farad-catalog/1`) engine, ETag cache & SHA-256 downloader.

Supports:
  - Static JSON catalogs (`https://.../catalog.json`, `file://...`, or local `.json` files)
  - GitHub Release repositories (`owner/repo` or `https://github.com/owner/repo`) auto-indexed into `.pkg`/`.mod` entries
  - Local workspace packages unified into the exact same entry schema
  - HTTP `ETag` / `If-None-Match` + `gzip` conditional caching under `~/.cache/farad-dock/catalogs/`
  - Strict SHA-256 verification before sideloading downloaded `.pkg`/`.mod` packages over RigWire
  - 1-click `farad-catalog/1` JSON export so any community developer can publish their own catalog
"""

from __future__ import annotations

import gzip
import hashlib
import json
import re
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Callable

from .packages import GROUP_LABELS

CATALOG_SCHEMA = "farad-catalog/1"
_GH_SLUG_RE = re.compile(r"^(?:https?://github\.com/)?([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+?)(?:\.git|/releases.*|/)?$")

# Ordered rich category definitions: (id, label, icon_name, description)
CATEGORIES: tuple[tuple[str, str, str, str], ...] = (
    ("all", "All Categories", "view-grid-symbolic", "Browse every package"),
    ("core", "Core Radio", "network-wireless-symbolic", "Essential transceiver & radio settings"),
    ("rf", "RF & Spectrum", "network-cellular-signal-excellent-symbolic", "VFO, scanners, spectrum & propagation"),
    ("digital", "Digital & APRS", "mail-send-receive-symbolic", "APRS, packet, CW, beacons & telemetry"),
    ("usb", "USB & Bridges", "drive-removable-media-symbolic", "USB gadget modes, CAT, HID, MIDI & WebUSB"),
    ("sys", "System & Recovery", "emblem-system-symbolic", "DFU, recovery, calibration, power & security"),
    ("tools", "Utilities & Files", "applications-utilities-symbolic", "File managers, hex viewers, clocks & benchmarks"),
    ("scripting", "Scripting & Macros", "utilities-terminal-symbolic", "Luau scripts, automation & workflows"),
    ("media", "Media & Graphics", "applications-graphics-symbolic", "Galleries, boot splashes, audio & visuals"),
    ("games", "Games & Fun", "applications-games-symbolic", "Pocket radio games, companions & toys"),
    ("dev", "Developer & SDK", "applications-engineering-symbolic", "SDK examples, diagnostics & test benches"),
)

CATEGORY_LABELS: dict[str, str] = {cid: lbl for cid, lbl, _ic, _desc in CATEGORIES}
CATEGORY_ICONS: dict[str, str] = {cid: ic for cid, _lbl, ic, _desc in CATEGORIES}

_CATEGORY_ALIASES: dict[str, str] = {
    "radio": "rf",
    "spectrum": "rf",
    "aprs": "digital",
    "packet": "digital",
    "cw": "digital",
    "system": "sys",
    "recovery": "sys",
    "utilities": "tools",
    "utils": "tools",
    "apps": "tools",
    "scripts": "scripting",
    "graphics": "media",
    "audio": "media",
    "examples": "dev",
    "sdk": "dev",
}

_STEM_CATEGORY_HINTS: dict[str, str] = {
    "vfo": "core",
    "settings": "core",
    "beacon": "digital",
    "aprs": "digital",
    "cw": "digital",
    "sstv": "digital",
    "spectrum": "rf",
    "scanner": "rf",
    "scripts": "scripting",
    "gallery": "media",
    "splash": "media",
    "buddy": "games",
    "snake": "games",
    "tetris": "games",
    "explorer": "tools",
    "hexview": "tools",
    "clock": "tools",
    "bench": "dev",
    "hello_c": "dev",
    "hello_rust": "dev",
}


def normalize_category(raw: str, *, filename: str = "", group: str = "") -> str:
    """Resolve a category id (including aliases and workspace stem heuristics) into a canonical `CATEGORIES` id."""
    stem = Path(filename).stem.lower() if filename else ""
    key = raw.strip().lower()
    if key in CATEGORY_LABELS and key != "all":
        return key
    if key in _CATEGORY_ALIASES:
        if key == "apps" and stem in _STEM_CATEGORY_HINTS:
            return _STEM_CATEGORY_HINTS[stem]
        return _CATEGORY_ALIASES[key]
    if stem in _STEM_CATEGORY_HINTS:
        return _STEM_CATEGORY_HINTS[stem]
    g = group.strip().lower()
    if g in CATEGORY_LABELS and g != "all":
        return g
    if g in _CATEGORY_ALIASES:
        return _CATEGORY_ALIASES[g]
    return "tools"


@dataclass
class BundleSpec:
    id: str
    name: str
    description: str
    category: str = "core"
    icon_name: str = "package-x-generic-symbolic"
    packages: list[str] = field(default_factory=list)
    source_id: str = "workspace"
    source_name: str = "Built-in"
    author: str = "Lattice Initiative"

    @classmethod
    def from_dict(cls, data: dict[str, Any], *, source_id: str = "remote", source_name: str = "Community") -> BundleSpec | None:
        name = str(data.get("name") or "").strip()
        pkgs = [str(x).strip() for x in (data.get("packages") or []) if str(x).strip()]
        if not name or not pkgs:
            return None
        cat = normalize_category(str(data.get("category") or "core"))
        return cls(
            id=str(data.get("id") or _slugify(name)),
            name=name,
            description=str(data.get("description") or ""),
            category=cat,
            icon_name=str(data.get("icon_name") or CATEGORY_ICONS.get(cat, "package-x-generic-symbolic")),
            packages=pkgs,
            source_id=source_id,
            source_name=source_name,
            author=str(data.get("author") or source_name),
        )


BUILTIN_BUNDLES: tuple[BundleSpec, ...] = (
    BundleSpec(
        id="starter-essentials",
        name="Starter Essentials",
        description="Daily-driver transceiver, settings, file explorer, clock & power management",
        category="core",
        icon_name="starred-symbolic",
        packages=["vfo.pkg", "settings.pkg", "explorer.pkg", "clock.pkg", "power.mod", "rtc.mod"],
    ),
    BundleSpec(
        id="system-recovery",
        name="System & Recovery Suite",
        description="DFU flasher, recovery console, calibration, storage, passcode & system modules",
        category="sys",
        icon_name="security-high-symbolic",
        packages=[
            "dfu.mod",
            "recovery.mod",
            "calib.mod",
            "storage.mod",
            "passcode.mod",
            "pkgman.mod",
            "sysinfo.mod",
            "panic.mod",
            "multiboot.mod",
            "lang.mod",
            "textinput.mod",
        ],
    ),
    BundleSpec(
        id="usb-rig-pack",
        name="USB & Rig Control Pack",
        description="Turn your radio into a USB CAT interface, storage drive, WebUSB, HID or MIDI device",
        category="usb",
        icon_name="drive-removable-media-symbolic",
        packages=["usb_cat.mod", "usb_link.mod", "usb_msc.mod", "usb_webusb.mod", "usb_hid.mod", "usb_midi.mod"],
    ),
    BundleSpec(
        id="field-ops-pack",
        name="Field Ops & Utilities",
        description="Portable ham toolkit: beacon, hex inspector, Luau scripts, gallery & companion",
        category="tools",
        icon_name="applications-utilities-symbolic",
        packages=["beacon.pkg", "explorer.pkg", "hexview.pkg", "scripts.pkg", "clock.pkg", "gallery.pkg", "buddy.pkg"],
    ),
    BundleSpec(
        id="developer-sdk-kit",
        name="Developer & SDK Kit",
        description="C & Rust KRX examples, performance benchmark, hex viewer & scripting host",
        category="dev",
        icon_name="applications-engineering-symbolic",
        packages=["hello_c.pkg", "hello_rust.pkg", "bench.pkg", "hexview.pkg", "scripts.pkg", "sysinfo.mod"],
    ),
)


def default_catalogs_config_path() -> Path:
    return Path.home() / ".config" / "farad-dock" / "catalogs.json"


def default_catalog_cache_dir() -> Path:
    return Path.home() / ".cache" / "farad-dock" / "catalogs"


@dataclass
class CatalogSource:
    id: str
    name: str
    url: str
    kind: str = "json"  # "json" | "github" | "file"
    enabled: bool = True
    description: str = ""
    homepage: str = ""
    etag: str = ""
    last_synced: int = 0
    package_count: int = 0

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> CatalogSource:
        return cls(
            id=str(data.get("id") or _slugify(str(data.get("name") or data.get("url") or "catalog"))),
            name=str(data.get("name") or "Community Catalog"),
            url=str(data.get("url") or ""),
            kind=str(data.get("kind") or "json"),
            enabled=bool(data.get("enabled", True)),
            description=str(data.get("description") or ""),
            homepage=str(data.get("homepage") or ""),
            etag=str(data.get("etag") or ""),
            last_synced=int(data.get("last_synced", 0) or 0),
            package_count=int(data.get("package_count", 0) or 0),
        )


def _slugify(text: str) -> str:
    s = re.sub(r"[^a-z0-9_-]+", "-", text.strip().lower()).strip("-")
    return s[:32] or "catalog"


def classify_catalog_url(raw: str) -> tuple[str, str, str]:
    """Classify user input into `(kind, normalized_url, default_name)`.

    Accepts:
      - Local path or `file://` URL -> `("file", path, stem)`
      - Direct `.json` HTTP(S) URL -> `("json", url, host)`
      - GitHub `owner/repo` or `https://github.com/owner/repo` -> `("github", slug, slug)`
    """
    s = raw.strip()
    if not s:
        raise ValueError("Enter a catalog URL, GitHub owner/repo, or local .json path")
    if s.startswith("file://"):
        p = Path(urllib.parse.unquote(urllib.parse.urlparse(s).path))
        return "file", str(p), p.stem.replace("_", " ").replace("-", " ").title()
    p_cand = Path(s).expanduser()
    if p_cand.is_file():
        return "file", str(p_cand.resolve()), p_cand.stem.replace("_", " ").replace("-", " ").title()
    if s.startswith(("http://", "https://")):
        parsed = urllib.parse.urlparse(s)
        if parsed.netloc.lower() == "github.com" and not parsed.path.lower().endswith(".json"):
            m = _GH_SLUG_RE.match(s)
            if m:
                slug = m.group(1)
                return "github", slug, slug
        host = parsed.netloc or "catalog"
        return "json", s, host
    m = _GH_SLUG_RE.match(s)
    if m:
        slug = m.group(1)
        return "github", slug, slug
    raise ValueError("Unsupported catalog address — enter an https://…/catalog.json URL, owner/repo, or local .json file")


def load_catalog_sources(config_path: Path | None = None) -> list[CatalogSource]:
    path = config_path or default_catalogs_config_path()
    if not path.is_file():
        return []
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
        items = raw.get("sources", []) if isinstance(raw, dict) else (raw if isinstance(raw, list) else [])
        return [CatalogSource.from_dict(x) for x in items if isinstance(x, dict) and x.get("url")]
    except Exception:
        return []


def save_catalog_sources(sources: list[CatalogSource], config_path: Path | None = None) -> None:
    path = config_path or default_catalogs_config_path()
    path.parent.mkdir(parents=True, exist_ok=True)
    payload = {"schema": CATALOG_SCHEMA, "sources": [asdict(s) for s in sources]}
    path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")


def _parse_icon_hex(hex_str: Any) -> bytes | None:
    if not isinstance(hex_str, str) or not hex_str.strip():
        return None
    try:
        raw = bytes.fromhex(hex_str.strip())
        return raw if len(raw) in (8, 32) else None
    except ValueError:
        return None


def _normalize_catalog_entry(raw: dict[str, Any], source: CatalogSource) -> dict[str, Any] | None:
    fname = str(raw.get("filename") or "").strip()
    dl_url = str(raw.get("download_url") or raw.get("url") or "").strip()
    if not fname and dl_url:
        fname = Path(urllib.parse.urlparse(dl_url).path).name
    if not fname or not fname.lower().endswith((".pkg", ".mod")):
        return None

    pkg_id = str(raw.get("id") or Path(fname).stem)
    name = str(raw.get("name") or Path(fname).stem.replace("_", " ").replace("-", " ").title())
    cat = normalize_category(str(raw.get("category") or raw.get("group") or ""), filename=fname)
    exec_type = str(raw.get("exec_type") or ("Module" if fname.lower().endswith(".mod") else "App"))
    caps_raw = raw.get("capabilities") or raw.get("caps") or []
    cap_list = [
        {"label": str(c), "sensitive": str(c) in ("RadioTx", "StorageAdmin", "FactoryCalib", "PowerManage")}
        for c in caps_raw
        if isinstance(c, str) and c.strip()
    ]
    return {
        "source_kind": "remote",
        "source_id": source.id,
        "source_name": source.name,
        "pkg_id": pkg_id,
        "name": name,
        "version": str(raw.get("version") or ""),
        "author": str(raw.get("author") or source.name),
        "summary": str(raw.get("summary") or raw.get("description") or ""),
        "group": cat,
        "filename": fname,
        "remote_path": f"/apps/{fname}",
        "exec_type": exec_type,
        "profile_label": str(raw.get("profile") or "KRX Package"),
        "size": int(raw.get("size", 0) or 0),
        "sha256": str(raw.get("sha256") or "").lower().removeprefix("sha256:"),
        "download_url": dl_url,
        "targets": [str(t) for t in (raw.get("targets") or [])],
        "tags": [str(t) for t in (raw.get("tags") or [])],
        "license": str(raw.get("license") or ""),
        "homepage": str(raw.get("homepage") or source.homepage or ""),
        "bitmap": _parse_icon_hex(raw.get("icon_16") or raw.get("icon_8")),
        "icon_asset": 0,
        "cap_list": cap_list,
        "built_exists": bool(dl_url),
        "crc_ok": True,
    }


def parse_catalog_document(doc: dict[str, Any], source: CatalogSource) -> tuple[CatalogSource, list[dict[str, Any]]]:
    """Parse a `farad-catalog/1` JSON dictionary into updated `CatalogSource` metadata + package entries."""
    if not isinstance(doc, dict):
        raise ValueError("Catalog JSON root must be an object")
    raw_pkgs = doc.get("packages") or doc.get("apps") or []
    if not isinstance(raw_pkgs, list):
        raise ValueError("Catalog 'packages' must be a list")

    updated = CatalogSource(
        id=str(doc.get("id") or source.id),
        name=str(doc.get("name") or source.name),
        url=source.url,
        kind=source.kind,
        enabled=source.enabled,
        description=str(doc.get("description") or source.description),
        homepage=str(doc.get("homepage") or source.homepage),
        etag=source.etag,
        last_synced=int(time.time()),
        package_count=0,
    )
    entries: list[dict[str, Any]] = []
    for item in raw_pkgs:
        if isinstance(item, dict):
            norm = _normalize_catalog_entry(item, updated)
            if norm is not None:
                entries.append(norm)
    updated.package_count = len(entries)
    return updated, entries


def _cache_file_for(source: CatalogSource, cache_dir: Path) -> Path:
    h = hashlib.sha256(f"{source.kind}:{source.url}".encode("utf-8")).hexdigest()[:16]
    return cache_dir / f"{_slugify(source.id)}_{h}.json"


def load_cached_catalog(source: CatalogSource, *, cache_dir: Path | None = None) -> list[dict[str, Any]]:
    cdir = cache_dir or default_catalog_cache_dir()
    cfile = _cache_file_for(source, cdir)
    if not cfile.is_file():
        return []
    try:
        doc = json.loads(cfile.read_text(encoding="utf-8"))
        _src, entries = parse_catalog_document(doc, source)
        return entries
    except Exception:
        return []


def _fetch_http_json(url: str, *, etag: str = "", timeout: float = 12.0) -> tuple[dict[str, Any] | None, str]:
    headers = {
        "User-Agent": "FaradDock/2.0",
        "Accept": "application/json",
        "Accept-Encoding": "gzip",
    }
    if etag:
        headers["If-None-Match"] = etag
    req = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read()
            if resp.headers.get("Content-Encoding", "").lower() == "gzip":
                raw = gzip.decompress(raw)
            new_etag = str(resp.headers.get("ETag") or etag)
            return json.loads(raw.decode("utf-8")), new_etag
    except urllib.error.HTTPError as exc:
        if exc.code == 304:
            return None, etag
        raise


def sync_catalog_source(
    source: CatalogSource,
    *,
    cache_dir: Path | None = None,
    force: bool = False,
    timeout: float = 12.0,
) -> tuple[CatalogSource, list[dict[str, Any]]]:
    """Fetch (with ETag conditional caching) and parse a remote JSON, GitHub Release, or local file catalog."""
    cdir = cache_dir or default_catalog_cache_dir()
    cdir.mkdir(parents=True, exist_ok=True)
    cfile = _cache_file_for(source, cdir)

    if source.kind == "file":
        doc = json.loads(Path(source.url).read_text(encoding="utf-8"))
        updated, entries = parse_catalog_document(doc, source)
        cfile.write_text(json.dumps(doc), encoding="utf-8")
        return updated, entries

    if source.kind == "github":
        api_url = f"https://api.github.com/repos/{source.url}/releases?per_page=10"
        doc_raw, new_etag = _fetch_http_json(api_url, etag="" if force else source.etag, timeout=timeout)
        if doc_raw is None and cfile.is_file():
            doc = json.loads(cfile.read_text(encoding="utf-8"))
            updated, entries = parse_catalog_document(doc, source)
            return updated, entries
        releases = doc_raw if isinstance(doc_raw, list) else []
        seen: set[str] = set()
        pkgs: list[dict[str, Any]] = []
        for rel in releases:
            tag = str(rel.get("tag_name") or "").lstrip("v")
            author = str((rel.get("author") or {}).get("login") or source.url.split("/", 1)[0])
            rel_url = str(rel.get("html_url") or f"https://github.com/{source.url}")
            for a in rel.get("assets", []):
                fname = str(a.get("name") or "")
                if not fname.lower().endswith((".pkg", ".mod")) or fname in seen:
                    continue
                seen.add(fname)
                pkgs.append({
                    "id": f"{_slugify(source.url)}.{Path(fname).stem}",
                    "name": Path(fname).stem.replace("_", " ").replace("-", " ").title(),
                    "version": tag,
                    "author": author,
                    "category": "sys" if fname.lower().endswith(".mod") else "apps",
                    "summary": str(rel.get("name") or f"GitHub release {tag}"),
                    "filename": fname,
                    "size": int(a.get("size", 0) or 0),
                    "sha256": str(a.get("digest") or "").removeprefix("sha256:"),
                    "download_url": str(a.get("browser_download_url") or ""),
                    "homepage": rel_url,
                })
        synth = {
            "schema": CATALOG_SCHEMA,
            "id": _slugify(source.url),
            "name": source.name or source.url,
            "description": f"GitHub Releases from {source.url}",
            "homepage": f"https://github.com/{source.url}",
            "packages": pkgs,
        }
        source.etag = new_etag
        updated, entries = parse_catalog_document(synth, source)
        cfile.write_text(json.dumps(synth), encoding="utf-8")
        return updated, entries

    doc_raw, new_etag = _fetch_http_json(source.url, etag="" if force else source.etag, timeout=timeout)
    if doc_raw is None and cfile.is_file():
        doc = json.loads(cfile.read_text(encoding="utf-8"))
        updated, entries = parse_catalog_document(doc, source)
        return updated, entries
    if not isinstance(doc_raw, dict):
        raise ValueError("Invalid catalog response")
    source.etag = new_etag
    updated, entries = parse_catalog_document(doc_raw, source)
    cfile.write_text(json.dumps(doc_raw), encoding="utf-8")
    return updated, entries


def download_catalog_package(
    pkg: dict[str, Any],
    *,
    cache_dir: Path | None = None,
    progress_cb: Callable[[float], None] | None = None,
    timeout: float = 25.0,
) -> Path:
    """Download a remote catalog `.pkg`/`.mod` binary into cache and strictly verify SHA-256 if declared."""
    url = str(pkg.get("download_url") or "").strip()
    if not url:
        raise ValueError("Package has no download URL")
    fname = Path(str(pkg.get("filename") or "package.pkg")).name
    expected_sha = str(pkg.get("sha256") or "").strip().lower().removeprefix("sha256:")

    dl_dir = (cache_dir or default_catalog_cache_dir()) / "downloads"
    dl_dir.mkdir(parents=True, exist_ok=True)
    key = hashlib.sha256(f"{url}|{expected_sha}".encode("utf-8")).hexdigest()[:12]
    dest = dl_dir / f"{key}_{fname}"

    if dest.is_file() and expected_sha:
        if hashlib.sha256(dest.read_bytes()).hexdigest().lower() == expected_sha:
            if progress_cb:
                progress_cb(1.0)
            return dest

    parsed = urllib.parse.urlparse(url)
    if parsed.scheme == "file":
        src = Path(urllib.parse.unquote(parsed.path))
        data = src.read_bytes()
        if expected_sha and hashlib.sha256(data).hexdigest().lower() != expected_sha:
            raise ValueError("SHA-256 verification failed for local catalog file")
        dest.write_bytes(data)
        return dest
    if parsed.scheme not in ("http", "https"):
        raise ValueError(f"Unsupported download scheme: {parsed.scheme}")

    req = urllib.request.Request(url, headers={"User-Agent": "FaradDock/2.0"})
    h = hashlib.sha256()
    total_read = 0
    tmp = dest.with_suffix(dest.suffix + ".part")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            total_len = int(resp.headers.get("Content-Length") or pkg.get("size") or 0)
            with tmp.open("wb") as out_f:
                while True:
                    chunk = resp.read(16384)
                    if not chunk:
                        break
                    out_f.write(chunk)
                    h.update(chunk)
                    total_read += len(chunk)
                    if progress_cb and total_len > 0:
                        progress_cb(min(1.0, total_read / float(total_len)))
        actual_sha = h.hexdigest().lower()
        if expected_sha and actual_sha != expected_sha:
            tmp.unlink(missing_ok=True)
            raise ValueError(f"SHA-256 mismatch: expected {expected_sha[:12]}…, got {actual_sha[:12]}…")
        tmp.replace(dest)
        return dest
    except Exception:
        tmp.unlink(missing_ok=True)
        raise


def parse_catalog_bundles(doc: dict[str, Any], source: CatalogSource) -> list[BundleSpec]:
    """Extract optional community `bundles` declarations from a `farad-catalog/1` document."""
    raw_b = doc.get("bundles") if isinstance(doc, dict) else None
    if not isinstance(raw_b, list):
        return []
    out: list[BundleSpec] = []
    for item in raw_b:
        if isinstance(item, dict):
            b = BundleSpec.from_dict(item, source_id=source.id, source_name=source.name)
            if b is not None:
                out.append(b)
    return out


def load_cached_catalog_bundles(source: CatalogSource, *, cache_dir: Path | None = None) -> list[BundleSpec]:
    cdir = cache_dir or default_catalog_cache_dir()
    cfile = _cache_file_for(source, cdir)
    if not cfile.is_file():
        return []
    try:
        doc = json.loads(cfile.read_text(encoding="utf-8"))
        return parse_catalog_bundles(doc, source)
    except Exception:
        return []


def resolve_bundle_packages(
    bundle: BundleSpec,
    catalog_by_fname: dict[str, dict[str, Any]],
    catalog_by_id: dict[str, dict[str, Any]] | None = None,
) -> list[dict[str, Any]]:
    """Resolve a `BundleSpec`'s package list against available workspace + remote catalog entries."""
    resolved: list[dict[str, Any]] = []
    seen: set[str] = set()
    by_id = catalog_by_id or {}
    for ref in bundle.packages:
        pkg = catalog_by_fname.get(ref) or by_id.get(ref)
        if pkg is not None:
            fn = str(pkg.get("filename", ref))
            if fn not in seen:
                seen.add(fn)
                resolved.append(pkg)
    return resolved


def export_workspace_catalog(
    workspace_pkgs: list[dict[str, Any]],
    *,
    name: str = "Farad Community Catalog",
    base_url: str = "",
    description: str = "Exported Farad .pkg/.mod package catalog",
    bundles: list[BundleSpec] | None = None,
) -> dict[str, Any]:
    """Generate a ready-to-host `farad-catalog/1` JSON index from built workspace packages."""
    base = base_url.rstrip("/")
    entries: list[dict[str, Any]] = []
    included_fnames: set[str] = set()
    for p in workspace_pkgs:
        if not p.get("built_exists"):
            continue
        bpath = Path(str(p.get("built_path") or ""))
        if not bpath.is_file():
            continue
        raw = bpath.read_bytes()
        sha = hashlib.sha256(raw).hexdigest()
        fname = str(p.get("filename") or bpath.name)
        included_fnames.add(fname)
        dl = f"{base}/{fname}" if base else bpath.resolve().as_uri()
        cat = normalize_category(str(p.get("category") or p.get("group") or ""), filename=fname, group=str(p.get("group") or ""))
        entry: dict[str, Any] = {
            "id": str(p.get("pkg_id") or Path(fname).stem),
            "name": str(p.get("name") or Path(fname).stem),
            "version": str(p.get("version") or "0.1.0"),
            "author": str(p.get("author") or "Lattice Initiative"),
            "category": cat,
            "summary": str(p.get("summary") or CATEGORY_LABELS.get(cat, "Farad Package")),
            "filename": fname,
            "exec_type": str(p.get("exec_type") or "App"),
            "size": len(raw),
            "sha256": sha,
            "download_url": dl,
            "targets": ["uv-k1", "uv-k10pro"],
            "capabilities": [c["label"] for c in (p.get("cap_list") or []) if isinstance(c, dict)],
        }
        bmp = p.get("bitmap")
        if isinstance(bmp, (bytes, bytearray)) and len(bmp) in (8, 32):
            entry["icon_16"] = bytes(bmp).hex()
        elif isinstance(bmp, tuple) and len(bmp) == 3 and isinstance(bmp[2], (bytes, bytearray)):
            entry["icon_16"] = bytes(bmp[2]).hex()
        entries.append(entry)

    bundle_dicts: list[dict[str, Any]] = []
    for b in (bundles if bundles is not None else list(BUILTIN_BUNDLES)):
        matching = [fn for fn in b.packages if fn in included_fnames]
        if matching:
            bundle_dicts.append({
                "id": b.id,
                "name": b.name,
                "description": b.description,
                "category": b.category,
                "icon_name": b.icon_name,
                "author": b.author,
                "packages": matching,
            })

    doc: dict[str, Any] = {
        "schema": CATALOG_SCHEMA,
        "id": _slugify(name),
        "name": name,
        "description": description,
        "updated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "packages": entries,
    }
    if bundle_dicts:
        doc["bundles"] = bundle_dicts
    return doc
