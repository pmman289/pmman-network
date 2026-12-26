// Shared by the browser, release CLI and Windows bundler. Only read the NSIS
// bootstrapper. The master independently validates the PE and archive CRC.
export const packageHeaderBytes = 1024 * 1024;

export function isUpdateFileName(name) {
  return /\.exe$/i.test(name) && !/(?:^|[-_\\/])setup\.exe$/i.test(name);
}

export function isUpdatePackage(metadata, version, compare) {
  return (
    metadata?.version === version &&
    (metadata.role === 'update' || (metadata.role === null && compare(version, '0.2.0-alpha') < 0))
  );
}

function requireFormat(valid) {
  if (!valid) throw new RangeError('Invalid PE version resource');
}

// Resolve RT_VERSION -> 1 -> language. Searching the entire executable for a
// UTF-16 marker would accept text from other resources or the archive.
function versionResource(bytes) {
  const data = new DataView(
    bytes.buffer,
    bytes.byteOffset,
    Math.min(bytes.length, packageHeaderBytes),
  );
  const u16 = (at) => data.getUint16(at, true);
  const u32 = (at) => data.getUint32(at, true);
  const pe = u32(0x3c);
  requireFormat(u16(0) === 0x5a4d && u32(pe) === 0x4550);
  const optional = pe + 24;
  const magic = u16(optional);
  requireFormat(magic === 0x10b || magic === 0x20b);
  const resourceRva = u32(optional + (magic === 0x10b ? 96 : 112) + 2 * 8);
  const sections = optional + u16(pe + 20);
  const count = u16(pe + 6);
  requireFormat(resourceRva && count > 0 && count <= 96);
  function offset(rva) {
    for (let i = 0; i < count; i++) {
      const section = sections + 40 * i;
      const delta = rva - u32(section + 12);
      if (delta >= 0 && delta < u32(section + 16)) return u32(section + 20) + delta;
    }
    throw new RangeError('Unmapped PE resource');
  }
  const base = offset(resourceRva);
  function entry(dir, id) {
    const names = u16(dir + 12);
    const ids = u16(dir + 14);
    for (let i = 0; i < ids; i++) {
      const at = dir + 16 + (names + i) * 8;
      if (id !== null && u32(at) !== id) continue;
      const target = u32(at + 4);
      requireFormat(Boolean(target >>> 31) === (id !== null));
      return base + (target & 0x7fffffff);
    }
    throw new RangeError('Missing PE resource');
  }
  const leaf = entry(entry(entry(base, 16), 1), null);
  const start = offset(u32(leaf));
  const size = u32(leaf + 4);
  requireFormat(size > 0 && size <= 0xffff && start + size <= data.byteLength);
  return new DataView(data.buffer, data.byteOffset + start, size);
}

// VS_VERSION_INFO contains DWORD-aligned blocks with UTF-16 keys. Binary
// values measure bytes, while string lengths count UTF-16 code units.
function* blocks(view, start, end) {
  const u16 = (at) => view.getUint16(at, true);
  const align = (n) => (n + 3) & ~3;
  const text = (a, b) =>
    new TextDecoder('utf-16le', { fatal: true }).decode(
      new Uint8Array(view.buffer, view.byteOffset + a, b - a),
    );
  for (let pos = start; pos < end;) {
    const next = pos + u16(pos);
    requireFormat(next <= end && next >= pos + 8);
    let nul = pos + 6;
    while (nul < next && u16(nul) !== 0) nul += 2;
    requireFormat(nul + 2 <= next);
    const value = align(nul + 2);
    const string = u16(pos + 4) === 1;
    const stop = value + u16(pos + 2) * (string ? 2 : 1);
    requireFormat(stop <= next);
    yield {
      key: text(pos + 6, nul),
      value: string ? text(value, stop).replace(/\0$/, '') : null,
      children: () => blocks(view, align(stop), next),
    };
    pos = align(next);
  }
}

export function readPackageMetadata(bytes) {
  try {
    const view = versionResource(bytes);
    const [root] = blocks(view, 0, view.byteLength);
    requireFormat(root.key === 'VS_VERSION_INFO');
    let metadata = null;
    for (const group of root.children()) {
      if (group.key !== 'StringFileInfo') continue;
      for (const language of group.children()) {
        const fields = new Map();
        for (const { key, value } of language.children()) {
          requireFormat(value !== null && !fields.has(key));
          fields.set(key, value);
        }
        const version = fields.get('ProductVersion');
        const role = fields.get('PmmanPackageRole') ?? null;
        requireFormat(fields.get('ProductName') === 'Pmman Network');
        requireFormat(version && version === fields.get('FileVersion'));
        requireFormat(!metadata || (metadata.version === version && metadata.role === role));
        metadata = { version, role };
      }
    }
    return metadata;
  } catch (error) {
    if (error instanceof RangeError || error instanceof TypeError) return null;
    throw error;
  }
}
