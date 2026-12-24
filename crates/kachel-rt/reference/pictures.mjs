// Writes `pictures.tsv`: the color that Google's own library chooses for a few made-up pictures, which the tests of
// `kachel/material` compare with (ADR 0092). The pictures are made of integers alone, as `picture` in the test makes them.
//   node pictures.mjs DIRECTORY > pictures.tsv
// DIRECTORY is as for `material.mjs`. The library starts from random clusters, so that its choice moves a little from run to run
// (hue and chroma by about 3); ours does not. The test allows for that.
const m = await import(process.argv[2] + '/index.js');
const SIDE = 96;
const kinds = {
  sky: (x, y, n) => [40 + (y >> 1) + n(12), 90 + (y >> 1) + n(12), 190 - (y >> 2) + n(12)],
  meadow: (x, y, n) => (y < 40 ? [120 + n(20), 170 + n(20), 220 + n(20)] : [50 + n(40), 120 + n(50), 30 + n(30)]),
  patches: (x, y, n) => [[200, 40, 50], [40, 60, 180], [240, 200, 60], [90, 90, 90]][((x >> 4) + (y >> 4)) & 3].map(c => c + n(10)),
  accent: (x, y, n) => (x > 80 && y > 80 ? [230 + n(20), 60 + n(20), 120 + n(20)] : Array(3).fill(40 + n(8))),
  noise: (x, y, n) => [n(256), n(256), n(256)],
  flat: () => [103, 80, 164],
};
for (const [name, make] of Object.entries(kinds)) {
  let seed = 7;
  const n = k => { seed = (seed * 1103515 + 12345) % 2147483647; return (seed >> 8) % k; };
  const pixels = [];
  for (let y = 0; y < SIDE; y++) for (let x = 0; x < SIDE; x++) pixels.push(m.argbFromRgb(...make(x, y, n)));
  const ranked = m.Score.score(m.QuantizerCelebi.quantize(pixels, 128));
  console.log([name, m.hexFromArgb(ranked[0])].join('\t'));
}
