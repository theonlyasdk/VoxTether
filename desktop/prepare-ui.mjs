import { access, chmod, copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
const shared = new URL('../shared/', import.meta.url);
const ui = new URL('./ui/', import.meta.url);
const tokens = JSON.parse(await readFile(new URL('tokens.json', shared), 'utf8'));
const variables = (items, suffix = '') => Object.entries(items).map(([key, value]) =>
  `  --${key.replace(/[A-Z]/g, (part) => '-' + part.toLowerCase())}: ${value}${suffix};`).join('\n');
const prefix = (prefix, items) => Object.fromEntries(Object.entries(items).map(([name, value]) => [`${prefix}-${name}`, value]));
const policies = JSON.parse(await readFile(new URL('policies.json', shared), 'utf8'));
await Promise.all([
  writeFile(new URL('policies.js', ui), 'export default ' + JSON.stringify(policies) + ';\n'),
  writeFile(new URL('main.js', ui), stripTypeScriptTypes(await readFile(new URL('./frontend/main.ts', import.meta.url), 'utf8'))),
  writeFile(new URL('tokens.css', ui), `:root {\n${variables(tokens.light)}\n${variables(prefix('radius', tokens.radius), 'px')}\n${variables(prefix('space', tokens.space), 'px')}\n${variables(prefix('type', tokens.type), 'px')}\n  --motion: ${tokens.motion.duration}ms ${tokens.motion.easing};\n}\n@media (prefers-color-scheme: dark) { :root {\n${variables(tokens.dark)}\n} }\n`),
  ...['instrument_sans.ttf', 'instrument_serif.ttf'].map((name) => copyFile(new URL(name, shared), new URL(name, ui))),
  copyFile(new URL('OFL.txt', shared), new URL('OFL.txt', ui)),
]);

if (process.platform === 'darwin') {
  const helpers = new URL('./resources/', import.meta.url);
  const candidates = [process.env.VOXTETHER_LIBUSB, '/opt/homebrew/lib/libusb-1.0.0.dylib', '/usr/local/lib/libusb-1.0.0.dylib'].filter(Boolean);
  const available = await Promise.all(candidates.map(async (path) => {
    try { await access(path); return path; } catch { return null; }
  }));
  const library = available.find(Boolean);
  if (!library) throw new Error('Install libusb before packaging the macOS client.');
  await mkdir(helpers, { recursive: true });
  const bundledLibrary = new URL('libusb-1.0.0.dylib', helpers);
  // Homebrew libraries may be read-only. Tauri overwrites its copy on subsequent builds.
  await chmod(bundledLibrary, 0o755).catch(error => {
    if (error.code !== 'ENOENT') throw error;
  });
  await copyFile(library, bundledLibrary);
  await chmod(bundledLibrary, 0o755);
}
