export function validUsername(value: string) {
  return /^(?!\.{1,2}$)[A-Za-z0-9_.-]{1,64}$/.test(value);
}

export function byteLength(value: string) {
  return new TextEncoder().encode(value).length;
}

export function validPassword(value: string) {
  const length = byteLength(value);
  return length >= 6 && length <= 256;
}

export function validIP(value: string, family?: number): boolean {
  if (value.includes(':')) {
    if (family === 4 || !/^[0-9A-Fa-f:.]+$/.test(value)) return false;
    // The browser URL parser implements canonical IPv6 syntax, including ::.
    try {
      return new URL(`https://[${value}]/`).hostname.startsWith('[');
    } catch {
      return false;
    }
  }
  const parts = value.split('.');
  return (
    family !== 6 &&
    parts.length === 4 &&
    parts.every((p) => /^(?:0|[1-9]\d{0,2})$/.test(p) && Number(p) <= 255)
  );
}

export function validCIDR(value: string, family?: number) {
  const [address, prefix, extra] = value.split('/');
  return (
    extra === undefined &&
    validIP(address, family) &&
    /^\d{1,3}$/.test(prefix ?? '') &&
    Number(prefix) <= (address.includes(':') ? 128 : 32)
  );
}

// Matches the node's WireGuard gateway checks. Wildcards are valid only for
// local listeners, never for advertised destinations or interface addresses.
export function unicastIP(value: string) {
  if (!validIP(value)) return false;
  if (value.includes(':')) {
    const host = new URL('https://[' + value + ']/').hostname;
    return host !== '[::]' && !/^\[ff[0-9a-f]{2}:/.test(host);
  }
  const first = Number(value.split('.')[0]);
  return value !== '0.0.0.0' && (first < 224 || first > 239);
}

export function validHost(host: string) {
  if (/^[\d.]+$/.test(host)) return validIP(host, 4);
  return (
    host.length <= 253 &&
    host
      .replace(/\.$/, '')
      .split('.')
      .every((part) => /^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?$/.test(part))
  );
}

export function endpointPort(value: string, ipOnly = false): number | undefined {
  const match = /^(?:\[([\da-fA-F:.]+)\]|([^:\s]+)):(\d{1,5})$/.exec(value);
  if (!match) return;
  const [, v6, host, digits] = match;
  if (!(v6 ? validIP(v6, 6) : ipOnly ? validIP(host, 4) : validHost(host))) return;
  if (!ipOnly && (v6 || validIP(host, 4)) && !unicastIP(v6 || host)) return;
  const port = Number(digits);
  if (port > 0 && port <= 65535) return port;
}

export function splitList(value: string) {
  return value.split(/[\s,;，；]+/).filter(Boolean);
}
export function cidrList(value: string) {
  const parts = [...new Set(splitList(value))];
  const invalid = parts.find((item) => !validCIDR(item));
  if (invalid) throw new Error(`无效的 IPv4 或 IPv6 CIDR「${invalid.slice(0, 80)}」`);
  return parts;
}
