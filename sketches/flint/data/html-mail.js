// The messages that came as HTML, as their senders wrote them. Pictures are beside this file.
//
// Mail without colours of its own is shown in Flint's dark reading look (css/mail-html.css).
// `cabins` was designed for a white page, so it is marked `paper: true` in mail.js and shown on one.

/** A newsletter designed for a white page: tables, inline styles, a big button */
export const cabins = `
<table width="100%" cellpadding="0" cellspacing="0" bgcolor="#f2f2f2"><tr><td align="center" style="padding:24px 0">
<table width="600" cellpadding="0" cellspacing="0" style="max-width:100%;background:#ffffff;font-family:Arial,sans-serif;color:#333333">
<tr><td><img src="data/pictures/cabins.png" width="600" height="200" alt="Two cabins by the water" style="display:block;max-width:100%"></td></tr>
<tr><td style="padding:28px 32px 8px"><h1 style="margin:0;font-size:26px;line-height:32px;color:#111111">Your weekend getaway awaits</h1></td></tr>
<tr><td style="padding:8px 32px;font-size:15px;line-height:22px">Quiet cabins by the water are <b>20% off</b> this month. Book by Sunday to keep the price, and bring a jumper.</td></tr>
<tr><td style="padding:8px 32px"><table width="100%" cellpadding="0" cellspacing="0" style="font-size:14px;line-height:22px"><tr>
<td width="50%" style="padding:12px;background:#fafafa;border:1px solid #eeeeee"><b>Pine Cabin</b><br><span style="color:#777777">Sleeps 4 · 129 a night</span></td>
<td width="50%" style="padding:12px;background:#fafafa;border:1px solid #eeeeee"><b>Harbour Loft</b><br><span style="color:#777777">Sleeps 2 · 99 a night</span></td>
</tr></table></td></tr>
<tr><td align="center" style="padding:20px 32px 28px"><a href="https://example.com/cabins" style="display:inline-block;padding:12px 28px;background:#c2492f;color:#ffffff;font-size:15px;font-weight:bold;text-decoration:none;border-radius:6px">See the cabins</a></td></tr>
<tr><td style="padding:16px 32px;font-size:11px;line-height:16px;color:#767676;border-top:1px solid #eeeeee">You get this because you signed up at cabins.example.com. <a href="https://example.com/unsubscribe" style="color:#767676">Unsubscribe</a></td></tr>
</table></td></tr></table>`;

/** A code review notification */
export const codeReview = `
<p><b>@samwhitlock</b> requested changes on this pull request.</p>
<p>In <a href="https://example.net/tidepool/cli/412">src/sync.rs</a>:</p>
<pre>&gt; let batch = fetch_page(token).await?;
&gt; for message in batch { store.insert(message)?; }</pre>
<p>This holds the write lock across the whole page. Can we insert in one transaction instead?</p>
<p>Two smaller things:</p>
<ul><li>The retry sleeps with the lock held as well.</li><li><code>fetch_page</code> could say in its name that it waits.</li></ul>
<p>—<br>Reply to this email directly, <a href="https://example.net/tidepool/cli/412">view it on Codeshed</a>, or <a href="https://example.net/unsubscribe">unsubscribe</a>.</p>`;

/** A reply with what it answers quoted under it */
export const theoReply = `
<div>Sounds good, Thursday at 6 works for me. I'll bring the new expansion.<div><br></div><div>— Theo</div></div><br>
<div>On Mon, Nov 2, 2026 at 9:12 AM Alex Rivera &lt;alex.rivera@example.com&gt; wrote:<br></div>
<blockquote>Board games Thursday? Priya might come too.</blockquote>`;

/** A picture in the text, and a file beside it */
export const signUps = `
<p>Hi Alex,</p>
<p>Here is where sign-ups landed this quarter. The full numbers are in the attached sheet.</p>
<p><img src="data/pictures/signups-chart.png" width="320" height="160" alt="Sign-ups by month"></p>
<p>— Ines</p>`;

/** A list and a code block */
export const release = `
<p>Hi Alex,</p>
<p>Release <code>v2.4.0</code> is tagged. Highlights:</p>
<ol><li>Faster sync for large folders</li><li>Fixed the timezone bug in reminders</li></ol>
<pre><code>cargo install tidepool-cli --version 2.4.0</code></pre>
<p>Thanks, <a href="mailto:sam.whitlock@example.org">Sam</a></p>`;

/** A plain newsletter with no colours of its own */
export const gardenClub = `
<h1>This week in the garden club</h1>
<p><img src="data/pictures/garden.png" width="600" height="160" alt="Shrubs, some with fruit"></p>
<p>Hello neighbours! The <strong>spring plant swap</strong> is on Saturday at 10 by the community hall. Bring cuttings, seeds, or just yourself.</p>
<ul><li>Tomato seedlings (six varieties)</li><li>Herb starter kits</li><li>Compost workshop at 11:30</li></ul>
<blockquote>The best time to plant a tree was twenty years ago. The second best is not during the car park resurfacing. Please check the noticeboard.</blockquote>
<p><a href="https://example.org/garden-club">See the full schedule</a></p>`;
