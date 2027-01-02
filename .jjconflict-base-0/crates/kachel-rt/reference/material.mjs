// Writes `material.tsv`: the roles that Google's own library gives, which the tests of `kachel/material` compare with (ADR 0092).
//   node material.mjs DIRECTORY > material.tsv
// DIRECTORY is the unpacked npm package @material/material-color-utilities 0.4.0. Some of its files import others without the
// ending `.js`, which Node does not accept: add it there first.
const m = await import(process.argv[2] + '/index.js');
const roles = 'primary onPrimary primaryContainer onPrimaryContainer inversePrimary primaryFixed primaryFixedDim onPrimaryFixed onPrimaryFixedVariant secondary onSecondary secondaryContainer onSecondaryContainer secondaryFixed secondaryFixedDim onSecondaryFixed onSecondaryFixedVariant tertiary onTertiary tertiaryContainer onTertiaryContainer tertiaryFixed tertiaryFixedDim onTertiaryFixed onTertiaryFixedVariant error onError errorContainer onErrorContainer surfaceDim surface surfaceTint surfaceBright surfaceContainerLowest surfaceContainerLow surfaceContainer surfaceContainerHigh surfaceContainerHighest onSurface onSurfaceVariant outline outlineVariant inverseSurface inverseOnSurface surfaceVariant background onBackground shadow scrim'.split(' ');
const snake = s => s.replace(/[A-Z]/g, c => '_' + c.toLowerCase());
const styles = {TonalSpot: m.SchemeTonalSpot, Vibrant: m.SchemeVibrant, Content: m.SchemeContent, Monochrome: m.SchemeMonochrome};
const seeds = ['#6750a4', '#cba6f7', '#4285f4', '#ff0000', '#1b5e20', '#ffd54f', '#5a5a5a', '#000000', '#ffffff'];
console.log(['seed', 'style', 'mode', ...roles.map(snake)].join('\t'));
for (const seed of seeds) for (const [name, S] of Object.entries(styles)) for (const dark of [false, true]) {
  const s = new S(m.Hct.fromInt(m.argbFromHex(seed)), dark, 0.0);
  console.log([seed, name, dark ? 'dark' : 'light', ...roles.map(r => { const c = s[r]; if (typeof c !== 'number') throw r; return m.hexFromArgb(c); })].join('\t'));
}
