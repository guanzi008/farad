"""Decentralized Farad Community Catalog v1 (`farad-catalog/1`) engine, ETag cache & SHA-256 downloader.

Supports:
  - Static JSON catalogs (`https://.../catalog.json`, `file://...`, or local `.json` files)
  - GitHub Release repositories (`owner/repo` or `https://github.com/owner/repo`) auto-indexed into `.krx`/`.mod` entries
  - Local workspace packages unified into the exact same entry schema
  - HTTP `ETag` / `If-None-Match` + `gzip` conditional caching under `~/.cache/kern-dock/catalogs/`
  - Strict SHA-256 verification before sideloading downloaded `.krx`/`.mod` packages over RigWire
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

CATEGORY_LABELS: dict[str, str] = {
    "all": "All Categories",
    "core": "Core",
    "sys": "System",
    "radio": "Radio & RF",
    "tools": "Tools",
    "usb": "USB",
    "games": "Games",
    "apps": "Apps",
    "examples": "Examples",
}


def default_catalogs_config_path() -> Path:
    return Path.home() / ".config" / "kern-dock" / "catalogs.json"


def default_catalog_cache_dir() -> Path:
    return Path.home() / ".cache" / "kern-dock" / "catalogs"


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
    if not fname or not fname.lower().endswith((".krx", ".mod")):
        return None

    pkg_id = str(raw.get("id") or Path(fname).stem)
    name = str(raw.get("name") or Path(fname).stem.replace("_", " ").replace("-", " ").title())
    cat = str(raw.get("category") or raw.get("group") or "apps").lower()
    if cat not in CATEGORY_LABELS:
        cat = "apps"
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
                if not fname.lower().endswith((".krx", ".mod")) or fname in seen:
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
    """Download a remote catalog `.krx`/`.mod` binary into cache and strictly verify SHA-256 if declared."""
    url = str(pkg.get("download_url") or "").strip()
    if not url:
        raise ValueError("Package has no download URL")
    fname = Path(str(pkg.get("filename") or "package.krx")).name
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


def export_workspace_catalog(
    workspace_pkgs: list[dict[str, Any]],
    *,
    name: str = "Farad Community Catalog",
    base_url: str = "",
    description: str = "Exported Farad .krx/.mod package catalog",
) -> dict[str, Any]:
    """Generate a ready-to-host `farad-catalog/1` JSON index from built workspace packages."""
    base = base_url.rstrip("/")
    entries: list[dict[str, Any]] = []
    for p in workspace_pkgs:
        if not p.get("built_exists"):
            continue
        bpath = Path(str(p.get("built_path") or ""))
        if not bpath.is_file():
            continue
        raw = bpath.read_bytes()
        sha = hashlib.sha256(raw).hexdigest()
        fname = str(p.get("filename") or bpath.name)
        dl = f"{base}/{fname}" if base else bpath.resolve().as_uri()
        entry: dict[str, Any] = {
            "id": str(p.get("pkg_id") or Path(fname).stem),
            "name": str(p.get("name") or Path(fname).stem),
            "version": str(p.get("version") or "0.1.0"),
            "author": str(p.get("author") or "Lattice Initiative"),
            "category": str(p.get("group") or "apps"),
            "summary": str(GROUP_LABELS.get(str(p.get("group", "")), "Farad Package")),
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
        entries.append(entry)
    return {
        "schema": CATALOG_SCHEMA,
        "id": _slugify(name),
        "name": name,
        "description": description,
        "updated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "packages": entries,
    }
