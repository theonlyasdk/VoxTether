import { access, chmod, copyFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
const shared = new URL('../shared/', import.meta.url);
const ui = new URL('./ui/', import.meta.url);
const tokens = JSON.parse(await readFile(new URL('tokens.json', shared), 'utf8'));
const variables = (items, suffix = '') => Object.entries(items).map(([key, value]) =>
  `  --${key.replace(/[A-Z]/g, (part) => '-' + part.toLowerCase())}: ${value}${suffix};`).join('\n');
const prefix = (prefix, items) => Object.fromEntries(Object.entries(items).map(([name, value]) => [`${prefix}-${name}`, value]));
const policies = JSON.parse(await readFile(new URL('policies.json', shared), 'utf8'));
const lightShadows = [
  '  --shadow-sm: 0 2px 6px rgba(14, 34, 26, 0.08);',
  '  --shadow-dropdown: 0 22px 54px rgba(14, 34, 26, 0.30), 0 10px 24px rgba(14, 34, 26, 0.18), 0 2px 6px rgba(14, 34, 26, 0.10);',
].join('\n');
const darkShadows = [
  '  --shadow-sm: 0 2px 8px rgba(0, 0, 0, 0.28);',
  '  --shadow-dropdown: 0 24px 60px rgba(0, 0, 0, 0.85), 0 10px 28px rgba(0, 0, 0, 0.65), 0 0 0 1px rgba(255, 255, 255, 0.08);',
].join('\n');
const darkVars = `${variables(tokens.dark)}\n${darkShadows}`;
await Promise.all([
  writeFile(new URL('policies.js', ui), 'export default ' + JSON.stringify(policies) + ';\n'),
  ...['main', 'effects', 'fx-model', 'fx-graph'].map(async (name) => {
    const source = await readFile(new URL(`./frontend/${name}.ts`, import.meta.url), 'utf8');
    await writeFile(new URL(`${name}.js`, ui), stripTypeScriptTypes(source));
  }),
  writeFile(
    new URL('tokens.css', ui),
    `:root {\n  color-scheme: light dark;\n${variables(tokens.light)}\n${lightShadows}\n${variables(prefix('radius', tokens.radius), 'px')}\n${variables(prefix('space', tokens.space), 'px')}\n${variables(prefix('type', tokens.type), 'px')}\n  --motion: ${tokens.motion.duration}ms ${tokens.motion.easing};\n}\n:root[data-theme="light"] { color-scheme: light; }\n:root[data-theme="dark"] {\n  color-scheme: dark;\n${darkVars}\n}\n@media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) {\n  color-scheme: dark;\n${darkVars}\n} }\n`,
  ),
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
