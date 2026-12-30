#!/usr/bin/env node
'use strict';
// Lane release packer for community theme (.lanetheme) and plugin (.zip) authors.
// Zero dependencies (pure Node.js built-ins: fs, path, crypto, zlib).
//
// Usage:
//   node scripts/pack-release.js <folder> [--out <archive>] [--url <https-download-url>] [--catalog <lane-catalog.json>]
//
// Examples:
//   node scripts/pack-release.js docs/themes/prism-classic --out dist/prism-classic.lanetheme
//   node scripts/pack-release.js docs/addons/example --url https://github.com/you/repo/releases/download/v1.0.0/example.zip --catalog lane-catalog.json

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const zlib = require('zlib');

const THEME_EXTS = new Set(['json', 'html', 'css', 'png', 'jpg', 'jpeg', 'webp', 'gif', 'svg', 'woff2', 'woff', 'ttf', 'md', 'txt']);
const ADDON_EXTS = new Set(['html', 'js', 'css', 'json', 'png', 'jpg', 'jpeg', 'webp', 'svg', 'woff2', 'woff', 'md', 'txt']);
const SKIP_DIRS = new Set(['.git', '.github', 'node_modules', '__MACOSX', 'dist', 'target']);
const SKIP_FILES = new Set(['.DS_Store', 'Thumbs.db', 'desktop.ini']);
const VALID_ID = /^[a-z0-9][a-z0-9-]{0,39}$/;

// Standard IEEE 802.3 CRC-32 table for ZIP headers.
const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    t[i] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function buildZip(entries) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const { name, data } of entries) {
    const nameBuf = Buffer.from(name, 'utf8');
    const crc = crc32(data);
    const comp = zlib.deflateRawSync(data, { level: 9 });
    const useDeflate = comp.length < data.length;
    const payload = useDeflate ? comp : data;
    const method = useDeflate ? 8 : 0;

    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6); // UTF-8 flag
    local.writeUInt16LE(method, 8);
    local.writeUInt16LE(0, 10);
    local.writeUInt16LE(0x21, 12); // deterministic DOS date 1980-01-01
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(payload.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    local.writeUInt16LE(0, 28);
    locals.push(local, nameBuf, payload);

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt16LE(method, 10);
    central.writeUInt16LE(0, 12);
    central.writeUInt16LE(0x21, 14);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(payload.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(nameBuf.length, 28);
    central.writeUInt16LE(0, 30);
    central.writeUInt16LE(0, 32);
    central.writeUInt16LE(0, 34);
    central.writeUInt16LE(0, 36);
    central.writeUInt32LE(0, 38);
    central.writeUInt32LE(offset, 42);
    centrals.push(central, nameBuf);

    offset += local.length + nameBuf.length + payload.length;
  }

  const centralBuf = Buffer.concat(centrals);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralBuf.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);

  return Buffer.concat([...locals, centralBuf, eocd]);
}

function walk(dir, relBase, allowedExts, out) {
  const items = fs.readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name));
  for (const item of items) {
    if (item.isSymbolicLink()) throw new Error(`Symlinks are not allowed: ${path.join(relBase, item.name)}`);
    if (item.isDirectory()) {
      if (SKIP_DIRS.has(item.name)) continue;
      walk(path.join(dir, item.name), relBase ? `${relBase}/${item.name}` : item.name, allowedExts, out);
    } else if (item.isFile()) {
      if (SKIP_FILES.has(item.name)) continue;
      const rel = relBase ? `${relBase}/${item.name}` : item.name;
      const ext = path.extname(item.name).slice(1).toLowerCase();
      if (!allowedExts.has(ext)) {
        throw new Error(`Disallowed file extension in package: ${rel}`);
      }
      if (!/^[A-Za-z0-9._/-]+$/.test(rel)) {
        throw new Error(`Unsafe file path characters: ${rel}`);
      }
      out.push({ name: rel, data: fs.readFileSync(path.join(dir, item.name)) });
    }
  }
}

function parseArgs(argv) {
  const args = { dir: '', out: '', url: '', catalog: '' };
  for (let i = 2; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--out' && argv[i + 1]) args.out = argv[++i];
    else if (a === '--url' && argv[i + 1]) args.url = argv[++i];
    else if (a === '--catalog' && argv[i + 1]) args.catalog = argv[++i];
    else if (a === '--help' || a === '-h') args.help = true;
    else if (!args.dir) args.dir = a;
  }
  return args;
}

function main() {
  const args = parseArgs(process.argv);
  if (args.help || !args.dir) {
    console.log('Usage: node scripts/pack-release.js <theme-or-addon-dir> [--out <file>] [--url <https-url>] [--catalog <lane-catalog.json>]');
    process.exit(args.help ? 0 : 1);
  }
  const root = path.resolve(args.dir);
  const themeManifest = path.join(root, 'theme.json');
  const addonManifest = path.join(root, 'addon.json');
  const isTheme = fs.existsSync(themeManifest);
  const isAddon = fs.existsSync(addonManifest);
  if (isTheme === isAddon) {
    throw new Error(`Folder must contain exactly one of theme.json or addon.json: ${root}`);
  }
  const kind = isTheme ? 'theme' : 'plugin';
  const manifest = JSON.parse(fs.readFileSync(isTheme ? themeManifest : addonManifest, 'utf8'));
  if (!VALID_ID.test(String(manifest.id || ''))) {
    throw new Error(`Invalid manifest id: ${manifest.id}`);
  }
  if (!String(manifest.name || '').trim()) {
    throw new Error('Manifest is missing "name"');
  }
  const version = String(manifest.version || '1.0.0').trim();
  const entries = [];
  walk(root, '', isTheme ? THEME_EXTS : ADDON_EXTS, entries);
  const maxFiles = isTheme ? 512 : 1024;
  const maxBytes = isTheme ? 32 << 20 : 64 << 20;
  if (entries.length > maxFiles) throw new Error(`Too many files (${entries.length} > ${maxFiles})`);
  const totalBytes = entries.reduce((sum, e) => sum + e.data.length, 0);
  if (totalBytes > maxBytes) throw new Error(`Unpacked package exceeds limit (${totalBytes} > ${maxBytes})`);

  const zipBuf = buildZip(entries);
  const sha256 = crypto.createHash('sha256').update(zipBuf).digest('hex');
  const defaultExt = isTheme ? '.lanetheme' : '.zip';
  const outPath = path.resolve(args.out || `${manifest.id}-${version}${defaultExt}`);
  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, zipBuf);

  const entry = isTheme
    ? {
        id: manifest.id,
        name: manifest.name,
        version,
        author: manifest.author || '',
        description: manifest.description || '',
        base: manifest.base === 'light' ? 'light' : 'dark',
        style: ['bare', 'blank'].includes(manifest.style) ? manifest.style : 'extend',
        tags: Array.isArray(manifest.tags) ? manifest.tags : [],
        url: args.url || `https://github.com/OWNER/REPO/releases/download/v${version}/${path.basename(outPath)}`,
        sha256,
        size: zipBuf.length,
      }
    : {
        id: manifest.id,
        name: manifest.name,
        version,
        author: manifest.author || '',
        description: manifest.description || '',
        permissions: Array.isArray(manifest.permissions) ? manifest.permissions : [],
        url: args.url || `https://github.com/OWNER/REPO/releases/download/v${version}/${path.basename(outPath)}`,
        sha256,
        size: zipBuf.length,
      };

  if (args.catalog) {
    const catPath = path.resolve(args.catalog);
    let cat = { name: manifest.author || manifest.name, plugins: [], themes: [] };
    if (fs.existsSync(catPath)) {
      cat = JSON.parse(fs.readFileSync(catPath, 'utf8'));
      if (!Array.isArray(cat.plugins)) cat.plugins = [];
      if (!Array.isArray(cat.themes)) cat.themes = [];
    }
    const bucket = isTheme ? cat.themes : cat.plugins;
    const idx = bucket.findIndex((x) => x.id === entry.id);
    if (idx >= 0) bucket[idx] = entry;
    else bucket.push(entry);
    fs.mkdirSync(path.dirname(catPath), { recursive: true });
    fs.writeFileSync(catPath, `${JSON.stringify(cat, null, 2)}\n`, 'utf8');
  }

  console.log(`Packed ${kind}: ${outPath}`);
  console.log(`Files:  ${entries.length} (${totalBytes} bytes unpacked, ${zipBuf.length} bytes zip)`);
  console.log(`SHA256: ${sha256}`);
  console.log('\nlane-catalog.json entry:');
  console.log(JSON.stringify(entry, null, 2));
}

try {
  main();
} catch (err) {
  console.error(`ERROR: ${err.message}`);
  process.exit(1);
}
