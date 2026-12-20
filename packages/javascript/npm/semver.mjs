/** Deterministic npm version matching for registry-backed Carrot dependencies. */
export function version(text) {
  const match = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$/.exec(text);
  if (!match) return null;
  const core = match.slice(1, 4).map(Number);
  const pre = match[4]?.split('.') ?? [];
  if (!core.every(Number.isSafeInteger) || pre.some(p => /^0\d+$/.test(p))) return null;
  return { core, pre };
}

export function compare(a, b) {
  for (let i = 0; i < 3; i++) if (a.core[i] !== b.core[i]) return Math.sign(a.core[i] - b.core[i]);
  if (!a.pre.length || !b.pre.length) return Math.sign(b.pre.length - a.pre.length);
  for (let i = 0; i < Math.min(a.pre.length, b.pre.length); i++) {
    const x = a.pre[i], y = b.pre[i];
    if (x === y) continue;
    const nx = /^\d+$/.test(x), ny = /^\d+$/.test(y);
    if (nx && ny && x.length !== y.length) return Math.sign(x.length - y.length);
    return nx !== ny ? (nx ? -1 : 1) : x < y ? -1 : 1;
  }
  return Math.sign(a.pre.length - b.pre.length);
}

const stable = core => ({core, pre: []});
const upper = (core, part) => stable(core.map((v, i) => i < part ? v : i === part ? v + 1 : 0));
const take = (operator, v) => ({operator, v});
const term = /^(\^|~|<=|>=|[=<>])?v?((?:0|[1-9]\d*|[xX*])(?:\.(?:0|[1-9]\d*|[xX*])){0,2})([-+].+)?$/;

function partial(text) {
  const m = term.exec(text);
  if (!m) throw new Error(`Unsupported npm version requirement: ${text}`);
  const raw = m[2].split('.');
  const i = raw.findIndex(v => /^[xX*]$/.test(v));
  const parts = i === -1 ? raw.length : i;
  if (m[3] && parts !== 3 || raw.slice(parts).some(v => !/^[xX*]$/.test(v))) {
    throw new Error(`Invalid npm version requirement: ${text}`);
  }
  const exact = version([...raw.slice(0, parts), '0', '0', '0'].slice(0, 3).join('.') + (m[3] ?? ''));
  if (!exact) throw new Error(`Invalid npm version requirement: ${text}`);
  return [m[1] ?? '=', exact, parts];
}

function comparator(text) {
  const [op, v, parts] = partial(text);
  if (parts === 0) {
    if (op === '>' || op === '<') return [take('<', stable([0, 0, 0]))];
    return [];
  }
  if (op === '^' || op === '~') {
    const first = v.core.findIndex(n => n !== 0);
    const pivot = op === '~' ? Math.min(1, parts - 1) : first < 0 ? parts - 1 : first;
    return [take('>=', v), take('<', upper(v.core, pivot))];
  }
  if (parts === 3) return [take(op, v)];
  if (op === '=') return [take('>=', v), take('<', upper(v.core, parts - 1))];
  if (op === '>') return [take('>=', upper(v.core, parts - 1))];
  if (op === '<=') return [take('<', upper(v.core, parts - 1))];
  return [take(op, v)];
}

export function range(text) {
  if (typeof text !== 'string' || text.length > 256) throw new Error('Invalid npm version requirement');
  const groups = text.trim().split(/\s*\|\|\s*/).map(part => {
    if (!part || part === '*') return [];
    const hyphen = /^(\S+)\s+-\s+(\S+)$/.exec(part);
    if (hyphen) {
      const [opLo, lo] = partial(hyphen[1]);
      const [opHi, hi, parts] = partial(hyphen[2]);
      if (opLo !== '=' || opHi !== '=' || parts === 0) throw new Error('Invalid npm hyphen range');
      return [take('>=', lo), parts === 3 ? take('<=', hi) : take('<', upper(hi.core, parts - 1))];
    }
    return part.replace(/([<>=~^]+)\s+(?=[v\dxX*])/g, '$1').split(/\s+/).flatMap(comparator);
  });
  return candidate => groups.some(group => {
    if (candidate.pre.length && !group.some(({v}) => v.pre.length && v.core.every((n, i) => n === candidate.core[i]))) return false;
    return group.every(({operator, v}) => {
      const n = compare(candidate, v);
      return operator === '=' ? n === 0 : operator === '<' ? n < 0 :
        operator === '<=' ? n <= 0 : operator === '>' ? n > 0 : n >= 0;
    });
  });
}
