// Dragging a picture with Ctrl, Shift or Alt held, in the app's real window:
// what the computer-use tool can't do. Run in crates/sg-app:
//   nsh test ui-tests/picture-drags.test.ts --target windows --headless
// Pictures of the window land in .nsh/picture-drags-*.png.
import { expect, open, test } from "nsh/test";

test("Ctrl copies, Shift keeps straight, Alt goes to the cells", async () => {
  const app = await open("../nsh.json", { width: 1150, height: 816, network: "live" });
  // AutoRecover copies on this machine are asked about first; they stay.
  const asked = () => app.waitFor("Not Now", { timeout: 1500 }).then(() => true, () => false);
  while (await asked()) {
    await app.press("Not Now");
    await app.waitFor("Not Now", { state: "gone" });
  }

  // Dropped on the middle of the grid: at the corner of the cell there. The
  // window's size puts the middle inside that cell, off the handles.
  // NSH gives a test's own address as a bare path.
  const here = new URL("picture.svg", import.meta.url).href.replace(/^file:\/+/, "");
  const file = `file:///${here}`;
  const selected = (name: string) => app.waitUntil(() => app.value("id:name-box") === name);
  await app.dropFiles("id:grid", [file]);
  // What Excel calls an SVG.
  await selected("Graphic 1");
  // Its image is drawn by a worker, and nothing says when it is there.
  await app.wait(1000);

  /** The window after a drag with `keys` held, which is then undone. */
  const dragged = async (name: string, keys: string | null, x: number, y: number, after = "Graphic 1") => {
    if (keys) await app.keyboard.down(keys);
    await app.drag("id:grid", { x, y });
    if (keys) await app.keyboard.up(keys);
    await selected(after);
    await app.wait(300);
    const shot = await app.screenshot(`.nsh/picture-drags-${name}.png`);
    // The button: keys don't reach a window in the background.
    await app.press("label:Undo");
    await app.wait(300);
    return shot;
  };

  const plain = await dragged("plain", null, 120, 37);
  const straight = await dragged("straight", null, 120, 0);
  const shift = await dragged("shift", "shift", 120, 37);
  expect(shift).toEqual(straight);
  expect(shift).not.toEqual(plain);

  // A column is 64 points wide and a row 20 high.
  const cell = await dragged("cell", null, 64, 20);
  const alt = await dragged("alt", "alt", 50, 14);
  expect(alt).toEqual(cell);

  // The copy is what is selected afterwards.
  const moved = await dragged("moved", null, 200, 160);
  const ctrl = await dragged("ctrl", "ctrl", 200, 160, "Graphic 2");
  expect(ctrl).not.toEqual(moved);
}, 60000);