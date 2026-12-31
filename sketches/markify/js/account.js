// Whose library this is (account.rs). In the address:
//   account=signed-out   nobody is signed in: no library, nothing to search or play
//   account=new          an account with nothing in its library yet

import { alsoInHash } from "./address.js";
import { emptyLibrary, fillLibrary } from "./library.js";

const MADE_UP = "made-up";   // the one with the music of data/, which isn't in the address
let account = MADE_UP;

export const isSignedIn = () => account !== "signed-out";

function use(other) {
  if (other === account) return;
  account = other;
  (account === MADE_UP ? fillLibrary : emptyLibrary)();
}

export const leaveAccount = () => use("signed-out");

alsoInHash({
  names: ["account"],
  save: () => ({ account: account === MADE_UP ? null : account }),
  load: ({ account = MADE_UP }) => use(account),
});
