// Which view draws which layer, and which page is which. Start reading here.

import { followClicks } from "./actions.js";
import { address, followHash } from "./address.js";
import { layer } from "./draw.js";
import { html } from "./html.js";
import { followKeys } from "./keys.js";
import { followPointer } from "./tooltip.js";
import { composer } from "./views/compose.js";
import { conversationPage } from "./views/conversation.js";
import { findBar } from "./views/find.js";
import { bundlePage, folderPage, inboxPage, noAccountPage, resultsPage } from "./views/list.js";
import { menus } from "./views/menus.js";
import { notices } from "./views/notices.js";
import { fullReply } from "./views/reply.js";
import { searchSheet } from "./views/search.js";
import { settingsPage } from "./views/settings.js";
import { strip } from "./views/strip.js";
import { toastPill } from "./views/toast.js";

const pages = {
  inbox: inboxPage,
  group: bundlePage,
  folder: folderPage,
  results: resultsPage,
  email: conversationPage,
  compose: () => null,   // the composer covers the page
  settings: settingsPage,
  "no-account": noAccountPage,
};

function page() {
  const draw = pages[address.page.split("/")[0]] ?? inboxPage;
  return html`<div data-key="${address.page}">${draw()}</div>`;
}

layer("page", page);
layer("strip", strip);
layer("notices", notices);
layer("find", findBar);
layer("full-reply", fullReply);
layer("composer", composer);
layer("search", searchSheet);
layer("toast", toastPill);
layer("menu", menus);

followClicks();
followKeys();
followPointer();
followHash();
