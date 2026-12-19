// A 640 x 220 pixel landscape. Draw from back to front, with a fixed seed so
// a documentation rebuild never changes the skyline or the stars.
export function landscape() {
  let seed = 13;
  const rand = (n) => ((seed = (seed * 16807) % 2147483647) / 2147483647) * n;
  const out = [];
  const path = (fill, d) => out.push(`<path fill="${fill}" d="${d}"/>`);
  const rect = (x, y, w, h, fill) =>
    path(fill, `M${Math.round(x)} ${Math.round(y)}h${Math.round(w)}v${h}h-${Math.round(w)}z`);
  const group = (n, draw) => {
    out.push(`<g opacity="${n}">`);
    draw();
    out.push("</g>");
  };
  out.push(`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 220" shape-rendering="crispEdges">
  <defs>
    <linearGradient id="night" x2="0" y2="1">
      <stop stop-color="#121630"/><stop offset=".24" stop-color="#3d417a"/><stop offset=".43" stop-color="#996094"/>
      <stop offset=".61" stop-color="#fa846c"/><stop offset=".74" stop-color="#ffbc79"/>
    </linearGradient>
    <radialGradient id="glow"><stop stop-color="#fff38c"/><stop offset=".35" stop-color="#ff9257" stop-opacity=".84"/><stop offset="1" stop-color="#ff614e" stop-opacity="0"/></radialGradient>
    <linearGradient id="mist"><stop stop-color="#0d1020"/><stop offset=".28" stop-color="#0d1020" stop-opacity=".92"/><stop offset=".64" stop-color="#111331" stop-opacity="0"/></linearGradient>
    <linearGradient id="fade" x2="0" y2="1"><stop offset=".75" stop-color="#0b0e19" stop-opacity="0"/><stop offset="1" stop-color="#0b0e19"/></linearGradient>
  </defs>
  <rect width="640" height="220" fill="url(#night)"/>
  <ellipse cx="457" cy="123" rx="130" ry="115" fill="url(#glow)"/>`);
  for (let i = 0; i < 135; i++) {
    const x = rand(640),
      y = rand(85);
    group((0.22 + rand(0.7)).toFixed(2), () => {
      rect(x, y, 1, 1, "#ffefd8");
      if (i % 17 === 0) {
        rect(x - 1, y, 3, 1, "#ffeccd");
        rect(x, y - 1, 1, 3, "#fff3dc");
      }
    });
  }
  for (let y = -27; y <= 27; y++) {
    const r = Math.round(Math.sqrt(27.35 ** 2 - y * y));
    rect(457 - r, 116 + y, r * 2, 1, y < 9 ? "#fff6bd" : "#ffe7a1");
  }
  function cloud(x, y, w, color, light) {
    for (let i = 0; i < 8; i++) {
      const h = 1 + Math.floor(rand(4));
      rect(x + rand(w * 0.7), y - h + 1, rand(w * 0.3) + 5, h, color);
    }
    rect(x, y, w, 1, light);
    rect(x + 7, y + 2, w * 0.35, 1, light);
  }
  for (const [x, y, w] of [
    [283, 65, 67],
    [344, 74, 60],
    [529, 39, 76],
    [555, 43, 96],
    [246, 97, 84],
    [297, 91, 53],
    [574, 82, 74],
    [352, 109, 80],
    [466, 105, 39],
    [480, 102, 30],
    [385, 122, 61],
    [470, 130, 80],
  ]) {
    group(y > 99 ? 0.78 : 0.54, () =>
      cloud(x, y, w, y > 99 ? "#fa917c" : "#935e99", y > 80 ? "#ffb889" : "#d88ca4"),
    );
  }
  // Mountain silhouettes follow hand-set ridges. The foothills have a finer grain.
  function ridge(points, color, rough) {
    let d = "",
      i = 0,
      noise = 0;
    const heights = [];
    for (let x = 0; x < 640; x++) {
      while (points[i + 1][0] < x) i++;
      const [a, b] = points[i],
        [c, e] = points[i + 1];
      noise = noise * 0.78 + (rand(2) - 1) * rough;
      const y = Math.round(b + ((e - b) * (x - a)) / (c - a) + noise);
      heights.push(y);
      if (x === 0) d = "M0 " + y;
      if (heights[x - 1] !== y) d += "H" + x + "V" + y;
    }
    path(color, d + "H640V220H0Z");
    return heights;
  }
  ridge(
    [
      [0, 90],
      [296, 99],
      [325, 119],
      [361, 96],
      [403, 136],
      [418, 124],
      [457, 146],
      [498, 114],
      [532, 135],
      [610, 85],
      [640, 94],
    ],
    "#975880",
    1.3,
  );
  ridge(
    [
      [0, 89],
      [270, 126],
      [322, 91],
      [378, 145],
      [397, 140],
      [443, 159],
      [481, 138],
      [502, 146],
      [560, 94],
      [640, 128],
    ],
    "#584883",
    1.4,
  );
  ridge(
    [
      [0, 110],
      [271, 94],
      [348, 148],
      [381, 150],
      [428, 172],
      [495, 156],
      [553, 133],
      [640, 85],
    ],
    "#343563",
    1.1,
  );
  ridge(
    [
      [0, 114],
      [261, 141],
      [324, 136],
      [398, 167],
      [463, 176],
      [523, 151],
      [640, 124],
    ],
    "#25294e",
    0.9,
  );
  path("#e08085", "M370 164H516V205H361Z");
  for (let i = 0; i < 115; i++) {
    const y = 164 + Math.floor(rand(34));
    rect(370 + rand(117), y, rand(30) + 1, 1, "#995c85");
    if (i % 3 === 0) rect(444 + rand(23), y, rand(16) + 1, 1, "#ffbc8a");
  }
  function pine(x, y, h, col) {
    x = Math.floor(x);
    h = Math.floor(h);
    rect(x, y - h, 1, h, col);
    for (let i = 2; i < h * 0.92; i += Math.max(1, Math.floor(h / 13))) {
      const r = Math.round(i * 0.21 * (0.5 + rand(0.65)));
      rect(x - r, y - h + i, r * 2 + 1, 1 + Math.floor(h / 19), col);
      if (r > 2) rect(x - r + 1, y - h + i - 2, r * 2 - 1, 2, col);
    }
  }
  function forest(points, col, height, step) {
    const heights = ridge(points, col, 0.72);
    for (let i = 0; i < 640; i += step) pine(i, heights[i] + 2, height * (0.23 + rand(0.85)), col);
  }
  forest(
    [
      [0, 148],
      [275, 120],
      [348, 158],
      [410, 171],
      [449, 181],
      [505, 165],
      [617, 118],
      [640, 116],
    ],
    "#222144",
    9,
    2,
  );
  forest(
    [
      [0, 167],
      [221, 148],
      [293, 164],
      [312, 151],
      [361, 178],
      [429, 193],
      [499, 179],
      [541, 145],
      [640, 121],
    ],
    "#15172f",
    15,
    3,
  );
  const ink = "#0d1024",
    lit = "#ffac6f";
  ridge(
    [
      [0, 181],
      [262, 149],
      [322, 184],
      [395, 205],
      [462, 203],
      [500, 177],
      [510, 154],
      [525, 147],
      [560, 145],
      [640, 122],
    ],
    ink,
    1.2,
  );
  // Fire lookout, braces, railing, windows, antenna and power lines.
  function line(x, y, u, v, col) {
    const steps = Math.max(Math.abs(x - u), Math.abs(y - v));
    for (let k = 0; k <= steps; k++)
      rect(x + ((u - x) * k) / steps, y + ((v - y) * k) / steps, 1, 1, col);
  }
  const tower = "#19162d";
  for (const x of [529, 546]) rect(x, 106, 3, 43, tower);
  for (const y of [109, 128]) {
    line(530, y, 547, y + 19, tower);
    line(547, y, 530, y + 19, tower);
    rect(528, y, 22, 2, tower);
  }
  rect(521, 104, 36, 4, tower);
  rect(522, 99, 34, 1, tower);
  for (let x = 522; x < 557; x += 3) rect(x, 99, 1, 6, tower);
  rect(526, 89, 26, 15, tower);
  rect(527, 91, 23, 8, "#f87947");
  for (let x = 527; x < 550; x += 5) {
    rect(x, 91, 3, 7, x < 541 ? "#ffda86" : lit);
    rect(x + 3, 91, 1, 8, tower);
  }
  rect(522, 87, 34, 3, tower);
  for (let i = 0; i < 7; i++) rect(524 + i * 2, 87 - i, 30 - i * 4, 1, tower);
  rect(545, 68, 1, 18, ink);
  rect(543, 73, 5, 1, ink);
  rect(545, 67, 1, 1, "#ff9368");
  rect(532, 78, 3, 6, tower);
  line(528, 111, 513, 146, tower);
  line(530, 111, 515, 146, tower);
  for (let i = 0; i < 11; i++) rect(527 - i * 1.35, 114 + 3 * i, 4, 1, tower);
  for (const [x, y] of [
    [576, 114],
    [612, 107],
  ]) {
    rect(x, y, 2, 34, ink);
    rect(x - 3, y + 2, 8, 1, ink);
  }
  for (const [a, b, c, d] of [
    [553, 103, 577, 115],
    [577, 115, 613, 108],
    [613, 108, 640, 99],
  ]) {
    for (let x = a; x <= c; x++) {
      const t = (x - a) / (c - a);
      rect(x, b + (d - b) * t + 19 * t * (1 - t), 1, 1, ink);
    }
  }
  for (const [x, y, h] of [
    [282, 164, 42],
    [303, 180, 24],
    [326, 190, 18],
    [565, 148, 24],
    [584, 144, 52],
    [601, 145, 37],
    [624, 147, 91],
    [640, 145, 56],
    [498, 187, 23],
    [511, 171, 37],
    [340, 214, 36],
    [364, 216, 24],
    [487, 214, 33],
  ])
    pine(x, y, h, ink);
  rect(0, 0, 640, 220, "url(#mist)");
  rect(0, 0, 640, 220, "url(#fade)");
  return out.join("") + "</svg>";
}
