// Small blocklist for free text on public profiles (hate terms, nazi symbols/slogans, slurs).
// Pure (no imports) so Node unit tests can load it.
//
// Matching:
// 1. "spaced": lowercase, accents stripped, leetspeak mapped, anything that is not a letter or
//    digit becomes a separator. Terms must match whole words (optional plural "s"), and each letter
//    may be repeated ("niiiggerrr"), but never fewer times than in the term (so "Niger" is fine).
//    Checked both with and without the leet mapping, so numeric codes like 1488 still match.
// 2. "squashed": separators removed; only long, specific phrases are matched here
//    ("h.e.i.l h-i-t-l-e-r"), because short words would hit innocent text ("class", "Scunthorpe").
//
// Deliberate omissions: bare "kkk" (Brazilian laughter, "kkkkk") and bare "88" (too broad).
// "nigger" is word-only (the squashed pass would hit "sniggering").
// So "skkkate", "kkkkk" and "Kakaka" are allowed.

const WORDS = [
  // nazi / white supremacist slogans and codes
  "heil hitler", "sieg heil", "1488", "14 88", "white power", "white pride", "white supremacy",
  "ku klux klan", "gas the jews", "poder branco", "orgulho branco", "supremacia branca",
  "morte aos judeus", "morte aos negros", "hitler estava certo", "hitler was right",
  // EN slurs
  "nigger", "niggers", "faggot", "kike", "chink", "wetback", "raghead", "spic",
  // PT slurs / hate phrases
  "crioulo imundo", "negro imundo", "preto imundo", "macaco imundo", "judeu imundo",
];

const SQUASHED = [
  "heilhitler", "siegheil", "whitepower", "whitepride", "whitesupremacy", "kukluxklan",
  "gasthejews", "poderbranco", "orgulhobranco", "supremaciabranca", "faggot",
];

// Swastikas, SS runes (Greek koppa-like stigma, lightning emoji pair, runic sowilo pair).
const SYMBOLS = /[卐卍]|ϟ\s*ϟ|⚡️?\s*⚡|ᛋ\s*ᛋ/u;

const LEET: Record<string, string> = { "0": "o", "1": "i", "3": "e", "4": "a", "5": "s", "7": "t", "@": "a", $: "s" };

const base = (s: string) => s.toLowerCase().normalize("NFD").replace(/[̀-ͯ]/g, "");
const leet = (s: string) => s.replace(/[013457@$]/g, (c) => LEET[c]);
const spaced = (s: string) => " " + s.replace(/[^a-z0-9]+/g, " ").trim() + " ";

/** "nigger" -> n+i+g{2,}e+r+ : repeats allowed, never fewer than in the term. */
function runs(term: string): string {
  let out = "";
  for (let i = 0; i < term.length; ) {
    let j = i;
    while (term[j] === term[i]) j++;
    const c = term[i], n = j - i;
    out += c === " " ? " +" : n > 1 ? `${c}{${n},}` : `${c}+`;
    i = j;
  }
  return out;
}

const WORD_RE = new RegExp(`(?<=[ ])(?:${WORDS.map(runs).join("|")})s*(?=[ ])`);
const SQUASH_RE = new RegExp(SQUASHED.map(runs).join("|"));

/** True when the text contains a blocked term. */
export function isBlocked(text: string): boolean {
  if (SYMBOLS.test(text)) return true;
  const b = base(text);
  const l = leet(b);
  if (WORD_RE.test(spaced(b)) || WORD_RE.test(spaced(l))) return true;
  return SQUASH_RE.test(l.replace(/[^a-z0-9]+/g, ""));
}

/** First string value (any depth) that hits the blocklist, as a dotted path ("bio", "mix.2.title"); else null. */
export function blockedField(settings: unknown): string | null {
  const walk = (v: unknown, path: string, depth: number): string | null => {
    if (typeof v === "string") return isBlocked(v) ? path : null;
    if (depth > 6 || !v || typeof v !== "object") return null;
    for (const [k, x] of Object.entries(v as Record<string, unknown>)) {
      const p = path ? `${path}.${k}` : k;
      if (isBlocked(k)) return p;
      const hit = walk(x, p, depth + 1);
      if (hit) return hit;
    }
    return null;
  };
  return walk(settings, "", 0);
}
