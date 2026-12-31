// Which playlist folders are open: the same ones in the sidebar and in the library (src/folders.rs)

import { actions } from "./actions.js";
import { alsoInHash, write } from "./address.js";
import { draw } from "./draw.js";

let openFolders = new Set();

/** `path` is the folder's name after those of the folders it is in: "Moods/Late" */
export const isFolderOpen = (path) => openFolders.has(path);

actions({
  "toggle-folder"(path) {
    if (!openFolders.delete(path)) openFolders.add(path);
    write();
    draw();
  },
});

alsoInHash({
  names: ["folders"],
  save: () => ({ folders: [...openFolders].join(",") || null }),
  load: ({ folders }) => { openFolders = new Set((folders ?? "").split(",").filter(Boolean)); },
});
