// All the mail in the sketch, and who it is from. Everyone here is made up.
//
// A conversation: { id, account, subject, messages: [oldest … newest] } and, if wanted,
//   important: true          on the inbox itself; without it, in one of the bundles above the list
//   bundle: "people"         "notifications" or "invites" (which bundle, or its kind of mail)
//   pinned: true
// A message: { from, to, date, text } and, if wanted,
//   cc, bcc, unread: true, subject (when it isn't "Re: …"), files: [{ name, size }],
//   html: "<p>…"             shown instead of the text (data/html-mail.js)
//   paper: true              HTML designed for a white page: shown on one, as Flint does
//   folder                   "inbox" unless it says "archive", "drafts", "trash" or "spam"; mail from me is "sent"
//   failed: "why"            it couldn't be sent
// `id` is what the address bar shows: conversation 3 is #/email/3.

import { cabins, codeReview, gardenClub, release, signUps, theoReply } from "./html-mail.js";

/** The sketch's clock stands still, so a picture of it looks the same every day (a Wednesday) */
export const now = "2026-11-04T10:30";

export const accounts = [
  { id: "personal", name: "Alex Rivera", address: "alex.rivera@example.com", color: "#4e9bf5", kind: "Gmail", synced: 8214 },
  { id: "work", name: "Alex Rivera", address: "alex@example.org", color: "#e5684f", kind: "Gmail", synced: 31027 },
];

export const signature = "— Alex";

const person = (name, address) => ({ name, address });

const me = person("Alex Rivera", "alex.rivera@example.com");
const meAtWork = person("Alex Rivera", "alex@example.org");

const maya = person("Maya Chen", "maya.chen@example.com");
const theo = person("Theo Lindqvist", "theo.lindqvist@example.net");
const mum = person("Linda Rivera", "linda.rivera@example.com");
const priya = person("Priya Raghavan", "priya@example.net");
const someone = person("", "kestrel42@example.net");

const jonas = person("Jonas Abara", "jonas.abara@example.org");
const ruth = person("Ruth Delgado", "ruth.delgado@example.org");
const sam = person("Sam Whitlock", "sam.whitlock@example.org");
const ines = person("Ines Moreau", "ines.moreau@example.org");
const noor = person("Noor Haddad", "noor.haddad@example.org");
const office = [
  jonas, sam, ines, noor,
  person("Caleb Osei", "caleb.osei@example.org"),
  person("Greta Holm", "greta.holm@example.org"),
  person("Yuki Tanabe", "yuki.tanabe@example.org"),
  person("Bruno Castellan", "bruno.castellan@example.org"),
  person("Dilys Penhallow", "dilys.penhallow@example.org"),
];

const cabinsNews = person("Harbour & Pine Cabins", "hello@cabins.example.com");
const codeShed = person("Sam Whitlock", "notifications@codeshed.example.net");
const garden = person("Fernway Garden Club", "news@garden.example.org");
const library = person("Millbrook Library", "noreply@library.example.org");
const trains = person("Blue Line Alerts", "alerts@trains.example.net");
const bank = person("Example Savings", "statements@bank.example.com");
const parcels = person("Parcel Pigeon", "updates@parcels.example.com");
const dentist = person("Riverside Dental", "front.desk@dental.example.com");

export const conversations = [
  // ---------- today ----------
  {
    id: 1, account: "work", important: true, subject: "Q4 planning deck + budget",
    messages: [
      {
        from: jonas, to: [meAtWork], date: "2026-11-04T10:00", unread: true,
        text: "Both attached. The deck still needs the hiring slide; the budget is final.",
        files: [
          { name: "Q4 planning — platform team (final, v3).pptx", size: 4_812_330 },
          { name: "Budget 2027.xlsx", size: 48_210 },
          { name: "notes.txt", size: 912 },
        ],
      },
    ],
  },
  {
    id: 2, account: "personal", important: true, subject: "Your weekend getaway awaits",
    messages: [
      { from: cabinsNews, to: [me], date: "2026-11-04T09:50", unread: true, text: "Quiet cabins by the water are 20% off this month.", html: cabins, paper: true },
    ],
  },
  {
    id: 3, account: "personal", important: true, pinned: true, subject: "Lisbon in May?",
    messages: [
      { from: maya, to: [me, theo], date: "2026-10-26T18:12", text: "Hey both! Are we still on for Lisbon? I found flights for the 14th that aren't terrible.\n\nMaya" },
      { from: me, to: [maya, theo], date: "2026-10-26T19:40", text: "Yes! The 14th works for me. Want me to look at places in Alfama?" },
      { from: theo, to: [maya, me], date: "2026-10-27T08:05", text: "In. I can only do until the 21st though, I have to be back for my sister's thing.\n\nAlfama has a lot of stairs. I am pro stairs." },
      {
        from: me, to: [maya, theo], date: "2026-11-02T21:18",
        text: "Two options, both free 14–21 May:\n\n- Two bedrooms and a roof terrace, five minutes from the castle\n- Three bedrooms, no terrace, but a kitchen you could actually cook in\n\nI lean towards the terrace.",
      },
      {
        from: maya, to: [me, theo], cc: [priya], date: "2026-11-04T09:31", unread: true,
        text: "Booked the flights 🎉\n\nTerrace, obviously. Priya is thinking about joining for the weekend, so she's on this too. Alex, can you hold the flat until Friday?\n\nAlso: tram 28 at sunrise, non-negotiable.",
        files: [{ name: "Flight confirmation LIS 14 May.pdf", size: 182_400 }],
      },
    ],
  },
  {
    id: 4, account: "work", important: true, subject: "Re: [tidepool/cli] Batch inserts during sync (#412)",
    messages: [
      { from: codeShed, to: [meAtWork], date: "2026-11-04T09:20", unread: true, text: "samwhitlock requested changes on this pull request.", html: codeReview },
    ],
  },
  {
    id: 5, account: "personal", important: true, subject: "Board games Thursday?",
    messages: [
      { from: me, to: [theo], date: "2026-11-02T09:12", text: "Board games Thursday? Priya might come too." },
      { from: theo, to: [me], date: "2026-11-04T08:50", unread: true, text: "Sounds good, Thursday at 6 works for me. I'll bring the new expansion.", html: theoReply },
    ],
  },
  {
    id: 6, account: "personal", important: true, subject: "",
    messages: [
      { from: someone, to: [me], date: "2026-11-04T07:30", unread: true, text: "", files: [{ name: "IMG_2041.jpg", size: 2_301_552 }] },
    ],
  },
  {
    id: 7, account: "work", important: true,
    subject: "Office move: desks, keys, the plant nobody admits to owning, and everything else we still have to settle before the 23rd",
    messages: [
      {
        from: ruth, to: [meAtWork, ...office], cc: [person("Building desk", "desk@building.example.com")], date: "2026-11-04T07:02",
        text: "Morning all,\n\nWe get the keys on Friday the 20th and have to be out of here by Monday the 23rd. What I need from each of you by the end of this week:\n\n1. Which desk you'd like. First come, first served.\n2. Anything that needs two people to carry.\n3. Whether the large plant by the printer is yours. Someone waters it. I would like to know who.\n\nBoxes arrive on the 12th. Please label them on two sides.\n\nThank you,\nRuth\n\n-- \nRuth Delgado\nOperations",
      },
    ],
  },
  {
    id: 8, account: "personal", important: true, subject: "Sunday dinner",
    messages: [
      { from: mum, to: [me], date: "2026-11-04T05:30", unread: true, text: "Your father is making the lamb again. Bring the good bread from the bakery on the corner please! And your sister's casserole dish, if you still have it.\n\nLove, Mum" },
    ],
  },

  // ---------- yesterday ----------
  {
    id: 9, account: "work", important: true, subject: "Sign-ups by month",
    messages: [
      { from: ines, to: [meAtWork], cc: [jonas], date: "2026-11-03T16:45", text: "Here is where sign-ups landed this quarter. The full numbers are in the attached sheet.", html: signUps, files: [{ name: "signups-q3.csv", size: 3_400 }] },
    ],
  },
  {
    id: 10, account: "work", important: true, subject: "v2.4.0 is out",
    messages: [
      { from: sam, to: [meAtWork], date: "2026-11-03T08:30", text: "Release v2.4.0 is tagged.", html: release },
    ],
  },

  // ---------- earlier ----------
  {
    id: 11, account: "personal", important: true, subject: "Can you water the tomatoes?",
    messages: [
      { from: priya, to: [me], date: "2026-11-02T20:14", text: "Away Thursday to Sunday. Key is with the neighbour, watering can is under the bench. The basil is beyond saving, don't blame yourself." },
      { from: me, to: [priya], date: "2026-11-02T20:31", text: "Of course. I'll send tomato updates whether you want them or not." },
    ],
  },
  {
    id: 12, account: "work", important: true, subject: "Risks section: comments by Thursday",
    messages: [
      { from: jonas, to: [meAtWork], cc: [sam], date: "2026-11-01T14:10", unread: true, text: "I left a few questions in the risks section. Mostly about the hiring timeline." },
    ],
  },
  {
    id: 13, account: "work", important: true, subject: "Interview panel for the design role",
    messages: [
      { from: noor, to: [meAtWork, ines], date: "2026-10-29T11:26", text: "Three candidates next week. Could you each take one of the portfolio reviews? I've put suggested times in the shared calendar.", files: [{ name: "Portfolio review guide.docx", size: 96_440 }] },
    ],
  },
  {
    id: 14, account: "personal", important: true, subject: "Camera for sale",
    messages: [
      { from: someone, to: [me], date: "2026-10-28T19:03", text: "Still have the camera? I can pick it up this weekend." },
    ],
  },
  {
    id: 15, account: "work", important: true, subject: "Spring project with the marine lab",
    messages: [
      {
        from: meAtWork, to: [ines], date: "2026-10-22T09:58",
        text: "Hi Ines,\n\nThe lab would like us back from February to May. Past projects, for the proposal:\n- Tracking penguins in wildlife footage, on the ship itself.\n- A term of tide data.\n- Forecasting algae blooms.\n\nBest,\nAlex",
      },
      { from: ines, to: [meAtWork], date: "2026-10-22T10:00", subject: "Out of office until Monday", text: "Hi,\n\nI'm out of the office, back on Monday the 26th. I look forward to answering when I am.\n\nBest,\nInes" },
    ],
  },
  { id: 16, account: "personal", important: true, subject: "The recipe you asked for", messages: [{ from: mum, to: [me], date: "2026-10-21T12:20", text: "It's in the photo. Ignore what it says about the oven, everyone's is different.", files: [{ name: "recipe card.jpg", size: 1_204_000 }] }] },
  { id: 17, account: "work", important: true, subject: "Offsite: who is driving?", messages: [{ from: sam, to: [meAtWork, noor], date: "2026-10-19T15:44", text: "I have room for three and a very small dog." }] },
  { id: 18, account: "personal", important: true, subject: "Trail notes from Saturday", messages: [{ from: theo, to: [me], date: "2026-10-12T10:05", text: "Muddy but gorgeous. Avoid the lower path until it's dry." }] },
  { id: 19, account: "work", important: true, subject: "Notes from the retro", messages: [{ from: noor, to: [meAtWork], date: "2026-10-09T17:12", text: "Went well: the release. Went less well: the release party's playlist." }] },
  { id: 20, account: "personal", important: true, subject: "Lease renewal", messages: [{ from: priya, to: [me], date: "2026-09-28T08:41", text: "They want an answer by the end of the month. I say we stay." }] },
  { id: 21, account: "work", important: true, subject: "Conference talk: draft outline", messages: [{ from: ines, to: [meAtWork], date: "2026-09-14T13:37", text: "Twenty minutes is shorter than it sounds. I cut the history part." }] },
  { id: 22, account: "personal", important: true, subject: "Photos from the wedding", messages: [{ from: maya, to: [me, theo], date: "2025-09-02T21:15", text: "All 640 of them. The good ones are at the end." }] },

  // ---------- the bundles above the list ----------
  { id: 30, account: "personal", bundle: "notifications", subject: "This week in the garden club", messages: [{ from: garden, to: [me], date: "2026-11-04T03:30", unread: true, text: "The spring plant swap is on Saturday at 10.", html: gardenClub }] },
  { id: 31, account: "personal", bundle: "notifications", subject: "Your hold is ready for pickup", messages: [{ from: library, to: [me], date: "2026-11-03T20:30", unread: true, text: "“A Field Guide to Small Hours” is on the holds shelf until 11 November. Bring your card." }] },
  { id: 32, account: "personal", bundle: "notifications", subject: "Weekend service changes on the Blue line", messages: [{ from: trains, to: [me], date: "2026-11-03T13:30", text: "Buses replace trains between Millbrook and the harbour on Saturday and Sunday." }] },
  { id: 33, account: "personal", bundle: "notifications", subject: "Your October statement is available", messages: [{ from: bank, to: [me], date: "2026-11-02T06:30", text: "Sign in to see your statement. We will never ask for your password by email." }] },
  { id: 34, account: "personal", bundle: "notifications", subject: "Out for delivery: one box, slightly damp", messages: [{ from: parcels, to: [me], date: "2026-10-30T07:45", text: "Your parcel arrives today between 9 and 17." }] },
  { id: 35, account: "personal", bundle: "people", subject: "Choir on Tuesdays", messages: [{ from: person("Beatrix Vane", "beatrix.vane@example.com"), to: [me], date: "2026-11-02T18:00", unread: true, text: "We are short of basses. Are you a bass? You sound like a bass." }] },
  { id: 36, account: "personal", bundle: "people", subject: "Found your umbrella", messages: [{ from: person("Oskar Lindgren", "oskar.lindgren@example.net"), to: [me], date: "2026-11-01T11:30", text: "Green handle, slightly bent? It's behind the bar." }] },
  { id: 37, account: "work", bundle: "invites", subject: "Invitation: Design review @ Tue 14:00", messages: [{ from: ines, to: [meAtWork], date: "2026-11-04T06:30", unread: true, text: "You have been invited to Design review.\n\nTuesday 10 November, 14:00 – 14:45\nThe small room" }] },

  // ---------- sent, drafts ----------
  { id: 40, account: "personal", subject: "Rescheduling my cleaning", messages: [{ from: me, to: [dentist], date: "2026-10-29T10:15", text: "Could we move my appointment to the week after next? Any morning is fine." }] },
  { id: 41, account: "work", subject: "Purchase order 1182", messages: [{ from: meAtWork, to: [person("", "orders@supplies.example.com")], date: "2026-11-04T09:40", text: "Attached is PO 1182.", files: [{ name: "PO-1182.pdf", size: 61_200 }], failed: "The address was rejected by the server" }] },
  { id: 50, account: "personal", subject: "Gift idea for Priya", messages: [{ from: me, to: [theo], date: "2026-11-04T07:30", folder: "drafts", text: "What about a **film camera**? She mentioned it twice.\n\nWe could split it three ways with Maya." }] },
  { id: 51, account: "work", subject: "Proposal for the marine lab", messages: [{ from: meAtWork, to: [ines, jonas], cc: [ruth], date: "2026-11-03T18:22", folder: "drafts", text: "# What we'd do\n\nThree short projects instead of one long one:\n\n- Penguins\n- Tides\n- Algae", files: [{ name: "Budget sketch.xlsx", size: 22_700 }, { name: "Map of the harbour (annotated).png", size: 3_204_112 }] }] },
  { id: 52, account: "personal", subject: "", messages: [{ from: me, to: [], date: "2026-10-27T22:51", folder: "drafts", text: "Things to pack:" }] },

  // ---------- done, trash, spam ----------
  { id: 60, account: "personal", important: true, subject: "Your bike is ready", messages: [{ from: person("Spoke & Wheel", "workshop@bikes.example.com"), to: [me], date: "2026-10-30T16:20", folder: "archive", text: "New chain, new brake pads. It was the chain making that noise." }] },
  { id: 61, account: "work", important: true, subject: "Badge photo", messages: [{ from: ruth, to: [meAtWork], date: "2026-10-15T09:00", folder: "archive", text: "Got it, thanks. You blinked, but so did everyone." }] },
  { id: 62, account: "personal", bundle: "notifications", subject: "LAST CHANCE!! Everything must go", messages: [{ from: person("Deals Daily", "deals@shop.example.com"), to: [me], date: "2026-11-02T04:00", folder: "trash", text: "It has all been the last chance since March." }] },
  { id: 63, account: "personal", bundle: "notifications", subject: "You have won", messages: [{ from: person("", "prize@lottery.example.net"), to: [me], date: "2026-11-03T02:14", folder: "spam", unread: true, text: "Claim now." }] },
];
