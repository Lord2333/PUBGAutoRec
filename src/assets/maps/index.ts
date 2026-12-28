const GRID_OVERLAY = `<g stroke="#FFFFFF" stroke-opacity="0.08" stroke-width="0.6">
  <line x1="20" y1="0" x2="20" y2="80"/>
  <line x1="40" y1="0" x2="40" y2="80"/>
  <line x1="60" y1="0" x2="60" y2="80"/>
  <line x1="0" y1="20" x2="80" y2="20"/>
  <line x1="0" y1="40" x2="80" y2="40"/>
  <line x1="0" y1="60" x2="80" y2="60"/>
</g>`;

function buildSvgDataUri(body: string): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 80 80" width="80" height="80">${body}${GRID_OVERLAY}<rect x="0.5" y="0.5" width="79" height="79" fill="none" stroke="#FFFFFF" stroke-opacity="0.12" stroke-width="1"/></svg>`;
  return `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
}

// Crisp offline tactical topographic miniatures for every PUBG map + Manual F8 mode
const MAP_THUMBNAILS: Record<string, string> = {
  erangel: buildSvgDataUri(`
    <rect width="80" height="80" fill="#132536"/>
    <path d="M12,15 L36,11 L58,14 L69,24 L67,43 L56,52 L39,50 L23,53 L11,45 L9,28 Z" fill="#3B4F3B" stroke="#7A8F6B" stroke-opacity="0.45" stroke-width="1"/>
    <path d="M19,22 Q34,17 51,21 Q60,29 53,42 Q37,45 21,41 Q15,32 19,22 Z" fill="#4B6347"/>
    <path d="M27,27 Q39,23 47,29 Q46,38 34,37 Q24,35 27,27 Z" fill="#5D7452" fill-opacity="0.75"/>
    <path d="M18,29 C30,27 42,35 58,31" fill="none" stroke="#183247" stroke-width="2.5" stroke-linecap="round"/>
    <path d="M24,58 L54,56 L62,64 L51,71 L27,70 L18,64 Z" fill="#435741" stroke="#7A8F6B" stroke-opacity="0.4" stroke-width="0.9"/>
    <path d="M31,61 L48,60 L51,66 L32,66 Z" fill="#576B4E"/>
    <line x1="30" y1="51" x2="31" y2="58" stroke="#C8A96A" stroke-width="1.2"/>
    <line x1="49" y1="51" x2="48" y2="57" stroke="#C8A96A" stroke-width="1.2"/>
  `),

  miramar: buildSvgDataUri(`
    <rect width="80" height="80" fill="#182A38"/>
    <path d="M0,0 L80,0 L80,58 L64,63 L52,58 L39,65 L23,60 L12,68 L0,64 Z" fill="#7D6242"/>
    <path d="M8,8 L68,6 L73,34 L58,50 L36,48 L15,52 L6,35 Z" fill="#9A7B54"/>
    <path d="M16,14 L44,12 L56,26 L42,38 L19,35 Z" fill="#B29268" fill-opacity="0.8"/>
    <path d="M51,24 L69,20 L71,44 L54,47 Z" fill="#8C6E48"/>
    <path d="M12,24 Q30,28 45,20 T72,30" fill="none" stroke="#5E462C" stroke-width="1.3" stroke-opacity="0.65"/>
    <path d="M22,42 Q40,36 60,44" fill="none" stroke="#D1B284" stroke-width="1" stroke-opacity="0.55"/>
    <path d="M47,66 L61,64 L66,73 L50,75 Z" fill="#896C4A"/>
  `),

  sanhok: buildSvgDataUri(`
    <rect width="80" height="80" fill="#13333E"/>
    <path d="M16,13 L45,10 L65,18 L63,36 L44,41 L20,35 L13,24 Z" fill="#2F6240" stroke="#64A372" stroke-opacity="0.4" stroke-width="0.9"/>
    <path d="M25,18 L51,17 L55,30 L28,31 Z" fill="#3F7D50"/>
    <path d="M11,42 L35,44 L38,67 L17,68 L10,55 Z" fill="#2A5B3C" stroke="#64A372" stroke-opacity="0.38" stroke-width="0.9"/>
    <path d="M17,48 L30,49 L31,61 L18,61 Z" fill="#3E7A4E"/>
    <path d="M43,43 L67,41 L71,59 L56,70 L43,62 Z" fill="#326944" stroke="#64A372" stroke-opacity="0.4" stroke-width="0.9"/>
    <path d="M49,48 L62,48 L62,60 L50,61 Z" fill="#468A57"/>
    <circle cx="38" cy="24" r="4" fill="#63A86E" fill-opacity="0.55"/>
  `),

  vikendi: buildSvgDataUri(`
    <rect width="80" height="80" fill="#1A2C3E"/>
    <path d="M11,16 L33,9 L63,13 L71,30 L67,58 L47,70 L20,67 L10,49 Z" fill="#9BB0C4" stroke="#D9E7F4" stroke-opacity="0.5" stroke-width="1"/>
    <path d="M18,21 L54,17 L63,34 L55,56 L26,59 L16,42 Z" fill="#C4D5E5"/>
    <path d="M26,27 L49,25 L52,44 L30,47 Z" fill="#DCE8F4"/>
    <path d="M28,11 C36,27 42,35 37,48 C34,56 42,63 48,70" fill="none" stroke="#243C54" stroke-width="3.2" stroke-linecap="round"/>
    <path d="M43,39 C52,36 60,39 69,36" fill="none" stroke="#2B4661" stroke-width="2.2" stroke-linecap="round"/>
    <circle cx="40" cy="40" r="3.5" fill="#7D96AE" stroke="#E8F2FC" stroke-width="0.8"/>
  `),

  taego: buildSvgDataUri(`
    <rect width="80" height="80" fill="#162C3C"/>
    <path d="M6,10 L46,7 L40,36 L34,72 L8,69 L5,38 Z" fill="#3B5439" stroke="#769469" stroke-opacity="0.42" stroke-width="0.9"/>
    <path d="M13,18 L36,16 L32,42 L14,45 Z" fill="#4E6B47"/>
    <path d="M51,9 L74,13 L75,66 L44,72 L47,40 Z" fill="#425C3E" stroke="#769469" stroke-opacity="0.42" stroke-width="0.9"/>
    <path d="M54,22 L68,25 L68,54 L50,57 Z" fill="#57754E"/>
    <path d="M48,6 C43,28 43,45 38,74" fill="none" stroke="#1E3F54" stroke-width="5.5"/>
    <line x1="36" y1="26" x2="50" y2="27" stroke="#C9AE74" stroke-width="1.2"/>
    <line x1="34" y1="52" x2="48" y2="52" stroke="#C9AE74" stroke-width="1.2"/>
  `),

  deston: buildSvgDataUri(`
    <rect width="80" height="80" fill="#172834"/>
    <path d="M7,12 L48,8 L72,18 L73,54 L54,71 L14,68 L7,46 Z" fill="#384D43" stroke="#6C8778" stroke-opacity="0.4" stroke-width="0.9"/>
    <path d="M12,16 L44,14 L46,38 L14,40 Z" fill="#496054"/>
    <path d="M46,16 L67,22 L68,46 L48,46 Z" fill="#2A3E4A"/>
    <rect x="49" y="22" width="6" height="6" fill="#5F7482"/>
    <rect x="57" y="25" width="7" height="5" fill="#5F7482"/>
    <rect x="52" y="31" width="8" height="6" fill="#4D6270"/>
    <path d="M16,48 C28,44 37,56 54,53 C60,52 66,57 70,63" fill="none" stroke="#1D3645" stroke-width="3.2" stroke-linecap="round"/>
    <path d="M18,54 L42,52 L45,63 L19,63 Z" fill="#4E644C" fill-opacity="0.8"/>
  `),

  rondo: buildSvgDataUri(`
    <rect width="80" height="80" fill="#152E39"/>
    <path d="M8,12 L52,8 L72,16 L71,62 L52,72 L13,68 L7,42 Z" fill="#345A46" stroke="#6DA383" stroke-opacity="0.42" stroke-width="0.9"/>
    <path d="M15,17 L48,15 L63,27 L58,52 L22,56 L14,36 Z" fill="#467358"/>
    <path d="M22,23 Q40,18 54,28 Q47,42 29,43 Q19,35 22,23 Z" fill="#5B8B6C" fill-opacity="0.78"/>
    <path d="M10,50 C25,44 38,52 51,46 C60,42 66,46 72,43" fill="none" stroke="#1E4654" stroke-width="3" stroke-linecap="round"/>
    <circle cx="56" cy="24" r="4.5" fill="#204856" stroke="#74B094" stroke-opacity="0.5" stroke-width="0.8"/>
    <path d="M28,58 L46,56 L50,65 L27,66 Z" fill="#3B664F"/>
  `),

  paramo: buildSvgDataUri(`
    <rect width="80" height="80" fill="#1F2127"/>
    <path d="M8,14 L38,8 L71,15 L73,65 L45,73 L11,66 Z" fill="#484E3A" stroke="#858A68" stroke-opacity="0.4" stroke-width="0.9"/>
    <path d="M14,22 L40,14 L64,25 L62,58 L20,58 Z" fill="#5A6146"/>
    <path d="M22,12 L56,14 L62,33 L24,35 Z" fill="#383436"/>
    <circle cx="42" cy="21" r="7" fill="#5A2A1E" stroke="#E07A38" stroke-width="1.2"/>
    <circle cx="42" cy="21" r="3" fill="#F59E0B" fill-opacity="0.9"/>
    <path d="M40,28 C37,38 44,45 39,57" fill="none" stroke="#DF6B2C" stroke-width="2" stroke-linecap="round"/>
    <path d="M46,27 C52,35 55,44 59,54" fill="none" stroke="#C95623" stroke-width="1.4" stroke-linecap="round"/>
  `),

  karakin: buildSvgDataUri(`
    <rect width="80" height="80" fill="#14293B"/>
    <path d="M18,22 L40,14 L62,21 L66,46 L52,65 L24,63 L14,44 Z" fill="#8C714E" stroke="#C9AE82" stroke-opacity="0.48" stroke-width="1"/>
    <path d="M25,27 L42,21 L56,29 L55,49 L32,54 L22,42 Z" fill="#A68860"/>
    <path d="M32,31 L46,28 L49,43 L34,45 Z" fill="#BF9F74"/>
    <path d="M22,38 Q40,34 58,42" fill="none" stroke="#6B5235" stroke-width="1.2" stroke-opacity="0.6"/>
  `),

  haven: buildSvgDataUri(`
    <rect width="80" height="80" fill="#121A24"/>
    <path d="M12,14 L66,12 L70,58 L46,68 L14,64 Z" fill="#2A323D" stroke="#606E80" stroke-opacity="0.45" stroke-width="1"/>
    <rect x="20" y="20" width="14" height="10" fill="#3D4754"/>
    <rect x="38" y="18" width="20" height="12" fill="#36404C"/>
    <rect x="22" y="35" width="18" height="12" fill="#465160"/>
    <rect x="44" y="34" width="16" height="15" fill="#394350"/>
    <rect x="26" y="51" width="26" height="9" fill="#343D49"/>
    <circle cx="54" cy="24" r="2.2" fill="#F5A623"/>
    <circle cx="31" cy="41" r="2" fill="#F5A623" fill-opacity="0.8"/>
    <circle cx="51" cy="43" r="1.8" fill="#EF4444" fill-opacity="0.85"/>
  `),

  manual: buildSvgDataUri(`
    <rect width="80" height="80" fill="#141822"/>
    <circle cx="40" cy="40" r="26" fill="none" stroke="#F5A623" stroke-opacity="0.22" stroke-width="1"/>
    <circle cx="40" cy="40" r="15" fill="none" stroke="#F5A623" stroke-opacity="0.45" stroke-width="1.1"/>
    <line x1="40" y1="8" x2="40" y2="23" stroke="#F5A623" stroke-opacity="0.65" stroke-width="1.2"/>
    <line x1="40" y1="57" x2="40" y2="72" stroke="#F5A623" stroke-opacity="0.65" stroke-width="1.2"/>
    <line x1="8" y1="40" x2="23" y2="40" stroke="#F5A623" stroke-opacity="0.65" stroke-width="1.2"/>
    <line x1="57" y1="40" x2="72" y2="40" stroke="#F5A623" stroke-opacity="0.65" stroke-width="1.2"/>
    <circle cx="40" cy="40" r="4" fill="#F5A623"/>
    <rect x="52" y="57" width="22" height="15" rx="3" fill="#0F1116" stroke="#F5A623" stroke-opacity="0.7" stroke-width="0.9"/>
    <text x="63" y="67.5" text-anchor="middle" font-family="monospace" font-size="9" font-weight="700" fill="#F5A623">F8</text>
  `),
};

const FALLBACK_THUMBNAIL = buildSvgDataUri(`
  <rect width="80" height="80" fill="#171D28"/>
  <path d="M16,24 L42,14 L64,26 L62,56 L36,66 L15,52 Z" fill="#323C4B" stroke="#64748B" stroke-opacity="0.5" stroke-width="1"/>
  <path d="M24,31 L42,24 L54,34 L50,50 L28,51 Z" fill="#414E61"/>
  <circle cx="40" cy="40" r="3" fill="#F5A623"/>
`);

const MAP_ALIASES: Record<string, string> = {
  erangel: 'erangel',
  baltic_main: 'erangel',
  erangel_main: 'erangel',
  miramar: 'miramar',
  desert_main: 'miramar',
  sanhok: 'sanhok',
  savage_main: 'sanhok',
  vikendi: 'vikendi',
  dihorotok_main: 'vikendi',
  taego: 'taego',
  tiger_main: 'taego',
  deston: 'deston',
  kiki_main: 'deston',
  rondo: 'rondo',
  neon_main: 'rondo',
  paramo: 'paramo',
  chimera_main: 'paramo',
  karakin: 'karakin',
  summerland_main: 'karakin',
  haven: 'haven',
  heaven_main: 'haven',
  manual: 'manual',
};

export function getMapThumbnail(mapName: string): string {
  const key = mapName.trim().toLowerCase();
  const canonical = MAP_ALIASES[key] ?? key;
  return MAP_THUMBNAILS[canonical] ?? FALLBACK_THUMBNAIL;
}
