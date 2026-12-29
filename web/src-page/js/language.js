// Which language to ask the game server for.
//
// Servers know languages by Luanti's names and send translations only for exactly those: "de", not
// "de-DE" as browsers say. These are the languages of Luanti's own translation. Games may have
// others, but the reference client cannot ask for them either.
const KNOWN = new Set(
  `ar az bar be bg br ca cs cy da de dv el eo es es_US et eu fa fi fil fr ga gd gl he hi hu id io isv it ja
  jbo jv ka kab kk kmr kn ko kv kw ky lt lv lzh mi mn mr ms ms_Arab my nb nl nn oc pl pt pt_BR ro ru sk
  sl sr sr_Cyrl sr_Latn sv sw ta th tok tr tt uk vi zh_CN zh_TW`.split(/\s+/),
);
const OTHER_NAMES = { no: 'nb', ku: 'kmr', tl: 'fil' };

function luantiName(tag) {
  let locale;
  try {
    locale = new Intl.Locale(tag);
  } catch {
    return undefined;
  }
  const { language, region, script } = locale;
  if (language === 'zh') return locale.maximize().script === 'Hant' ? 'zh_TW' : 'zh_CN';
  return [`${language}_${region}`, `${language}_${script}`, language, OTHER_NAMES[language]].find((name) =>
    KNOWN.has(name),
  );
}

/** The first of the player's languages that Luanti has, or '' for English and if there is none. */
export function chooseLanguage(tags) {
  for (const tag of tags) {
    if (/^en\b/i.test(tag)) return '';
    const name = luantiName(tag);
    if (name) return name;
  }
  return '';
}
