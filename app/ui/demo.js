// The demo, for app store reviewers and anyone trying the App without a machine of
// their own. "Try the demo", where a code waits to pair the first machine, opens a
// made-up setup: two machines, their projects and conversations, whose agents
// answer by themselves. While it is open it stands in for the App's native side, so
// nothing reaches a Task Hub or a machine, nothing is signed, and no key or secret
// is read or kept. Leave, in Settings, ends it.
(() => {
  // What the made-up agents call the user in a room.
  const OWNER = "Demo";
  // A code that looks like a real one, and never pairs.
  const DEMO_CODE = "D3M0-C0DE";
  const REMEMBERED = "unimatrix-demo";
  const MOVING = ["queued", "running"];
  const NOTE = "(Transcribed from speech. It may contain recognition errors.)";
  const LISTENING = "(The user is listening.)";
  // Which decision was on screen as a message to a Director was sent, on a line of its own.
  const ABOUT = /\n*\(About (decision-[\w-]+)\.\)/;
  // The user's words without any of these, and whether they are listening rather than reading.
  const plain = (text) => text.replace(ABOUT, "").replace(NOTE, "").replace(LISTENING, "").trim();
  const listening = (text) => text.includes(NOTE) || text.includes(LISTENING);
  const now = () => Math.floor(Date.now() / 1000);
  /** When a schedule next runs after `after`, in this device's time, as a machine works it out in the schedule's zone. */
  function nextRunOf(schedule, after) {
    if (schedule.repeat === "every") return after + schedule.hours * 3600;
    if (schedule.repeat === "once") {
      const at = Math.floor(new Date(`${schedule.date}T${schedule.at}`).getTime() / 1000);
      return at > after - 60 ? Math.max(at, after) : null;
    }
    const [hours, minutes] = schedule.at.split(":").map(Number);
    const keys = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
    for (let day = 0; day < 8; day++) {
      const date = new Date(after * 1000);
      date.setDate(date.getDate() + day);
      date.setHours(hours, minutes, 0, 0);
      const at = Math.floor(date.getTime() / 1000);
      if (at > after && schedule.days.includes(keys[date.getDay()])) return at;
    }
    return null;
  }
  const newId = () => "xxxxxxxx-xxxx-4xxx-8xxx-xxxxxxxxxxxx".replace(/x/g, () => Math.floor(Math.random() * 16).toString(16));
  /** The same id for the same name on every visit, so a card moved or a voice picked stays as it is. */
  const fixedId = (name) => {
    let hash = 2166136261;
    const digits = "xxxxxxxx-xxxx-4xxx-8xxx-xxxxxxxxxxxx".replace(/x/g, () => {
      for (const character of name) hash = Math.imul(hash ^ character.charCodeAt(0), 16777619) >>> 0;
      hash = Math.imul(hash ^ 0x9e37, 16777619) >>> 0;
      return (hash & 15).toString(16);
    });
    return digits;
  };
  const copy = (value) => JSON.parse(JSON.stringify(value));
  const NOT_IN_DEMO = "That is not part of the demo.";
  const DIRECTOR_OFF = "This project's Director is switched off. Switch it on on the project first.";
  const DIRECTOR_REPLACED = "This project's Director has a newer conversation. Write to that one.";
  const DEMO_IMAGE = "4f1c2b8e-6a0d-4e57-9b3a-2c7d8e9f0a11";

  // Outside the App, such as app/ui/index.html opened in a browser, there is no
  // native side, and the demo is all there is.
  if (!window.__TAURI__) {
    window.__TAURI__ = {
      core: {
        Channel: class { onmessage = null; },
        invoke: async (command, args) => {
          if (command === "session_info") {
            return { task_hub: true, direct: true, hub_url: "https://unimatrix-eu.identivero.com", app_id: null, paired: [], mobile: /Android|iPhone|iPad/.test(navigator.userAgent), version: "demo", models: {}, efforts: {}, name: "" };
          }
          // Nothing paired and nowhere to pair, so Home shows the code and Try the demo.
          if (command === "api" && args?.method === "GET" && ["/v1/cards", "/v1/projects", "/v1/machines", "/v1/activity", "/v1/rooms", "/v1/sessions", "/v1/spoken", "/v1/models", "/v1/voices", "/v1/scheduled", "/v1/tasks/history", "/v1/decisions", "/v1/usage", "/v1/usage?refresh=1"].includes(args.path)) return [];
          if (command === "code_state" || command === "kept" || command === "watch_activity" || command === "update_state") return null;
          if (command === "show_code") return { code: DEMO_CODE, expires_in: 300, state: "waiting" };
          if (command === "files_list") return [];
          throw "Only the demo works outside the App.";
        },
      },
      // A window that is never minimised or hidden, which the lock asks about as it asks the App's.
      window: { getCurrentWindow: () => ({
        minimize() {}, toggleMaximize() {}, close() {},
        isMinimized: async () => false, isVisible: async () => true, onResized: async () => () => {}, onFocusChanged: async () => () => {},
      }) },
    };
  }
  const native = (command, args) => window.__TAURI__.core.invoke(command, args);

  // ---- the made-up machines ----------------------------------------------------------

  const COUPON_PLAN = `# Coupon reasons in the cart

The cart says why a coupon was refused: expired, not started yet, or below the minimum.
The cart API returns that reason instead of a plain "invalid".
Three files change, with a cart test for each reason.

## Change
- \`checkout/coupons.ts\` returns the reason instead of \`false\`.
- \`app/cart/CouponField.tsx\` shows it, such as "This coupon expired on 3 November."
- \`checkout/coupons.test.ts\` gets one test per reason.

## Check
\`npm test\`, and the cart in the browser with an expired code.`;

  const EXPORT_PLAN = `# Export orders as a spreadsheet

An Export button above the orders table downloads the orders the filters show, as a CSV file.
The server writes the file as it reads the orders, so a long export never waits in memory.

## Change
- \`admin/orders/export.ts\` streams the filtered orders as CSV.
- \`app/orders/OrdersTable.tsx\` gets the Export button.
- \`admin/orders/export.test.ts\` checks the columns and the filters.

## Check
\`npm test\`, and an export of last week's orders in the browser.`;

  // Its machines run Claude Code on High unless another reasoning is picked, as a Bridge Service's default does.
  const MODELS = [
    { harness: "claude", id: "opus", bridge_effort: "high", name: "Opus 5.5", description: "For complex work and everyday tasks", default: true, efforts: ["low", "medium", "high", "xhigh", "max"], default_effort: "high" },
    { harness: "claude", id: "fable", bridge_effort: "high", name: "Fable 5.2", description: "For your toughest challenges", default: false, efforts: ["low", "medium", "high", "xhigh", "max"], default_effort: "high" },
    { harness: "claude", id: "sonnet", bridge_effort: "high", name: "Sonnet 5.5", description: "Most efficient for simpler tasks", default: false, efforts: ["low", "medium", "high", "xhigh", "max"], default_effort: "medium" },
    { harness: "codex", id: "gpt-6.1-sol", name: "GPT-6.1-Sol", description: "", default: true, efforts: ["low", "medium", "high", "xhigh"], default_effort: "medium" },
    { harness: "codex", id: "gpt-6-astra", name: "GPT-6-Astra", description: "", default: false, efforts: ["low", "medium", "high"], default_effort: "medium" },
    { harness: "agy", id: "gemini-4-neon-high", name: "Gemini 4 Neon (High)", description: "", default: true, efforts: [], default_effort: null },
    { harness: "agy", id: "gemini-4-hydrogen-xhigh", name: "Gemini 4 Hydrogen (XHigh)", description: "", default: false, efforts: [], default_effort: null },
  ];

  const demoEffort = (harness) => ({ claude: "high", codex: "medium" })[harness];

  function makeWorld() {
    const at = now();
    // Each machine offers the agent programs it has, which the user switches its projects between.
    const studio = { id: fixedId("STUDIO-PC"), name: "STUDIO-PC", online: true, last_seen: at, os: "windows", offered: ["claude", "codex", "agy"] };
    const laptop = { id: fixedId("MACBOOK"), name: "MACBOOK", online: false, last_seen: at - 7800, os: "macos", offered: ["claude", "agy"] };
    const project = (name, harness, machine) => ({ id: fixedId(name), name, harness, machine_id: machine.id, access: "edit_folder" });
    const shop = project("Storefront", "claude", studio);
    const phone = project("Mobile App", "codex", studio);
    const billing = project("Billing API", "claude", laptop);
    const admin = project("Admin Dashboard", "claude", studio);
    const site = project("Marketing Site", "codex", studio);
    const pipeline = project("Data Pipeline", "agy", laptop);

    // Yesterday at three in the afternoon, in this device's time: yesterday at whatever hour the demo is opened.
    const today = new Date(at * 1000);
    const yesterday = Math.floor(new Date(today.getFullYear(), today.getMonth(), today.getDate() - 1, 15, 0, 0).getTime() / 1000);

    let age = 0;
    const card = (where, stage, title, extra = {}) => {
      age += 1;
      const updated = at - age * 1700;
      // `began` is how long before the second message the first was said, such as days for one picked up again, and
      // `first` is when it was said, where that must fall on a certain day.
      const { messages = [], began = 25 * 60, first = null, ...rest } = extra;
      // The newest message is said as the card last changed, the ones before a minute or two apart, and the first
      // longer before, so a conversation shows when it began and when it was taken up again.
      const said = [];
      for (let index = messages.length - 1, at = updated; index >= 0; index -= 1) {
        said[index] = at;
        at -= index === 1 ? began : 60 + ((index * 37) % 90);
      }
      if (first !== null) said[0] = first;
      return {
        id: newId(), project_id: where.id, machine_id: where.machine_id, project_name: where.name, title, stage,
        outcome: null, session_id: messages.length ? newId() : null, harness: messages.length ? where.harness : null, updated_at: updated, kind: "task",
        last_effort: messages.length ? demoEffort(where.harness) : undefined,
        current_instruction: MOVING.includes(stage) ? newId() : null, terminal: false, ask: null, proceeded: false, ...rest,
        messages: messages.map(([role, text, author], index) => ({ role, text, ...(author ? { author } : {}), queued: false, created_at: said[index] })),
      };
    };

    // Admin Dashboard's Director leads its work: it put the export on the board and handed it to an agent of its own,
    // whose plan waits on the Director, not the user, who may still press Proceed.
    admin.director = true;
    const exportAsk = { id: newId(), kind: "plan", plan: EXPORT_PLAN };
    const exporting = card(admin, "your_turn", "Export orders as a spreadsheet", {
      messages: [
        ["reply", "Carry out this board card: Export orders as a spreadsheet.\n\nAn Export button above the orders table downloads what the filters show, as CSV.", "Admin Dashboard Director"],
        ["project_agent", EXPORT_PLAN],
        ["note", "Its plan is with Admin Dashboard Director."],
      ],
      ask: exportAsk, ask_with: "Admin Dashboard Director", ask_with_id: exportAsk.id,
    });
    const directing = card(admin, "your_turn", "Director", {
      role: "director", harness: admin.harness,
      messages: [
        ["reply", "The team wants to download the orders table as a spreadsheet."],
        ["project_agent", "I put that on the board as one card, *Export orders as a spreadsheet*, and handed it to an agent of mine. Its plan is with me now: once it goes ahead, I'll check what it did when it's through."],
      ],
    });
    exporting.spawned_by = directing.id;
    const running = card(shop, "running", "Compress product images on upload", {
      proceeded: true,
      messages: [
        ["reply", "Product photos from the team are huge and the pages load slowly. Make them smaller when they're uploaded."],
        ["project_agent", "Photos resize to 2000 px on the long side and save as WebP at quality 80, keeping the original.\nA 6 MB photo will be stored under 500 KB.\n\n## Change\n- `src/upload/images.ts` resizes on upload.\n- `src/upload/resize.test.ts` checks the size."],
        ["reply", "Proceed"],
      ],
    });
    const notifications = card(phone, "running", "Push notifications when an order ships", {
      proceeded: true,
      messages: [
        ["reply", "Customers want to know when their order ships. Send them a notification."],
        ["project_agent", "Customers get one notification per shipment, with the tracking link.\nThe app asks for permission after the first order, not at launch.\n\n## Change\n- `src/notifications/` sends it.\n- `src/api/orders.ts` tells it when an order ships."],
        ["reply", "Proceed"],
      ],
    });
    // Proceed pressed while the image work changes Storefront's folder: a second agent works beside it, as in a second terminal.
    const queued = card(shop, "running", "Update the payment library", {
      proceeded: true,
      messages: [
        ["reply", "Update the payment library to its latest version and fix anything that changed."],
        ["project_agent", "The payment library goes from 4.2 to 5.0. Its `charge()` now takes an options object, so the three places that call it change with it.\n\n## Change\n- `package.json` gets 5.0.\n- `checkout/pay.ts`, `admin/refunds.ts` and `api/webhooks.ts` pass options."],
        ["reply", "Proceed"],
      ],
    });
    // Another Storefront conversation plans at the same time, since planning changes nothing.
    const searching = card(shop, "running", "Find why search is slow", {
      last_effort: "xhigh", helpers: [{ id: "index", task: "Check the search index", effort: "medium" }],
      messages: [["reply", "Search takes two seconds on the live site. Find out why, and don't change anything yet."]],
    });
    const cards = [
      card(shop, "your_turn", "Show delivery dates at checkout", {
        messages: [
          ["reply", "At checkout people keep asking when their order will arrive. Show a delivery date next to each shipping option."],
          ["project_agent", "Each shipping option shows its expected delivery date, such as \"Arrives Thu 14 Nov\".\nThe date comes from the warehouse cut-off time and the carrier's transit days, skipping weekends and holidays.\n\n## Change\n- `deliveryDate()` in `checkout/shipping.ts`\n- 6 new tests in `shipping.test.ts`"],
          ["reply", "Proceed"],
          ["project_agent", "Done. Each shipping option now shows its delivery date.\n\n- `deliveryDate()` in `checkout/shipping.ts`\n- weekends and holidays are skipped\n- 6 new tests in `shipping.test.ts`\n\nAll 214 tests pass. Shall I commit this?"],
          ["image", JSON.stringify({ id: DEMO_IMAGE, name: "checkout-delivery.png", caption: "The shipping options with their delivery dates" })],
        ],
      }),
      card(shop, "your_turn", "Clearer message when a coupon has expired", {
        messages: [
          ["reply", "When a coupon doesn't work the cart just says invalid code. Say why."],
          ["project_agent", "`checkout/coupons.ts` already knows each reason. It just returns `false`, so the cart can only say \"Invalid code\"."],
          ["project_agent", COUPON_PLAN],
        ],
        ask: { id: newId(), kind: "plan", plan: COUPON_PLAN },
      }),
      card(phone, "your_turn", "Dark mode for the settings screen", {
        first: yesterday,
        messages: [
          ["reply", "Add dark mode to the settings screen."],
          ["project_agent", "`src/theme/colors.ts` has the light colours as tokens, but the settings screen still has six hard-coded values. Moving those onto the tokens comes first."],
        ],
        ask: { id: newId(), kind: "question", questions: [{
          id: "follow", header: "Dark mode", question: "Should the settings screen follow the phone's setting, or have a switch of its own?", multiple: false,
          options: [{ label: "Follow the phone", description: "Dark when the phone is dark" }, { label: "A switch of its own", description: "Light, dark, or the phone's setting" }],
        }] },
      }),
      card(shop, "your_turn", "Fix the flaky checkout test", {
        messages: [
          ["reply", "The checkout test fails about one run in ten. Find out why."],
          ["said", "I found it. The test doesn't wait long enough for the payment, and the fix is one line."],
          ["project_agent", "Found it. `checkout.test.ts` waits a fixed 200 ms for the payment mock, which is sometimes slower on the build server. Waiting for the page instead, with `await screen.findByText(\"Paid\")`, fixes it.\n\nNothing has changed yet. Shall I make that change?"],
        ],
      }),
      running,
      notifications,
      queued,
      searching,
      exporting,
      directing,
      card(site, "your_turn", "Faster home page", {
        began: 3 * 86400 + 4000,
        messages: [
          ["reply", "The home page scores 61 on a phone. Make it faster."],
          ["said", "The home page is faster now. It scores 94 on a phone."],
          ["project_agent", "Done. The hero image is WebP in three sizes and the fonts no longer block the page. It now scores 94 on a phone.\n\nShall I commit this?"],
        ],
      }),
      card(billing, "drafting", "New conversation"),
      card(pipeline, "history", "Retry the nightly import", {
        outcome: "done",
        messages: [["project_agent", "Done. A failed import now tries again three times, ten minutes apart."]],
      }),
      card(shop, "history", "Free shipping banner", {
        outcome: "done",
        messages: [["project_agent", "Done. The banner shows the amount left and disappears once shipping is free. All tests pass."]],
      }),
      card(shop, "history", "Move images to the new CDN", {
        outcome: "failed",
        messages: [["system", "The Project Agent stopped: the CDN's API key is not set on this machine."]],
      }),
      card(phone, "history", "Remember the last delivery address", {
        outcome: "done",
        messages: [["project_agent", "Done. Checkout now starts with the last address used, and it can still be changed. 3 new tests."]],
      }),
      card(billing, "history", "Monthly revenue report", {
        outcome: "done",
        messages: [["project_agent", "Done. `GET /reports/revenue?month=2026-10` returns the PDF."]],
      }),
      // Another of the Director's agents: its card is done and merged, and it stays until the round's check, which comes
      // once the export is through too.
      card(admin, "your_turn", "Filter orders by date", {
        spawned_by: directing.id, waits_for: "check",
        messages: [
          ["reply", "Carry out this board card: Filter orders by date.\n\nThe orders table gets a From and a To date, which the export follows too.", "Admin Dashboard Director"],
          ["project_agent", "Done. The orders table filters by a From and a To date, and the address keeps both. 4 new tests, for the check to run."],
        ],
      }),
    ];

    const session = (where, title, secondsAgo, messages, extra = {}) => ({
      id: newId(), title, updated_at: at - secondsAgo, live: false, project_id: where.id, card_id: null, effort: demoEffort(where.harness), messages, ...extra,
    });
    const sessions = [
      session(shop, "Speed up the product page", 40, [
        ["reply", "The product page takes 3 seconds to load on a phone. Find out what's slow."],
        ["project_agent", "The gallery loads all 24 full-size photos up front. Loading the first one and fetching the rest as you swipe brings the page to 0.9 s on a mid-range phone.\n\nShall I make that change?"],
      ], { live: true }),
      session(phone, "Tidy the onboarding screens", 26 * 3600, [
        ["reply", "The onboarding has four screens that say almost the same thing. Make it two."],
        ["project_agent", "Done. Screens 2 and 3 are now one, and the last one ends on Sign in. The screenshots in the tests are updated."],
      ]),
      session(billing, "Invoice rounding", 4 * 86400, [
        ["reply", "Totals are off by a cent on some invoices."],
        ["project_agent", "Each line was rounded before adding up. They are now added first and rounded once."],
      ]),
    ];

    // Each conversation's whiteboard, made when first read, and the pictures on them, as a machine keeps them.
    const world = { app: newId(), machines: [studio, laptop], projects: [shop, phone, admin, site, billing, pipeline], cards, sessions, models: {}, efforts: {}, uses: [], grants: [], decided: [], tasks: [], rooms: [], whiteboards: {}, pictures: {} };
    // Someone let in to Storefront alone, on their own phone, who may approve plans there; and how letting in another goes.
    world.people = [{ app_id: fixedId("SAM-PHONE"), name: "Sam", device: "Sam's iPhone", version: "demo", added_at: at - 3 * 86400, owner: false, projects: { [shop.id]: "proceed" } }];
    world.pairing = { state: "idle" };
    // A room where Storefront asked Mobile App something before answering the user, and Billing API, whose machine is off.
    const launch = { id: fixedId("room:Launch"), version: 1, name: "Launch", closed: false, members: [shop, phone, billing], posts: [], asks: [], working: {} };
    world.rooms.push(launch);
    // Its posts keep their ids on every visit, so those read once stay read.
    const said = (author, kind, to, text, secondsAgo, extra = {}) => launch.posts.push({ id: fixedId(`post:Launch:${launch.posts.length}`), kind, author: keyOf(author), to: to.map(keyOf), text, transcribed: false, chain: [], answers: [], ending: null, at: at - secondsAgo, ...extra });
    said(null, "message", [shop, phone], "Is the checkout ready for the sale on Friday? Check the coupons and the app's cart.", 900, { transcribed: true });
    said(shop, "ask", [phone], "Does the app's cart use the same coupon check as the website?", 860);
    said(phone, "answer", [shop], "Yes. The app calls the same `/coupons/check` endpoint, so both carts say the same thing.", 820);
    said(shop, "answer", [null], "The checkout is ready. Coupons are checked in one place, on the website and in the app, and all 214 tests pass.", 780);
    said(phone, "plan", [], "The cart shows the sale price next to the old one.\nOne file changes, with a test.", 760);
    launch.posts.forEach((post) => { if (post.kind === "message" || post.kind === "ask") post.to.forEach((asked) => launch.asks.push({ post_id: post.id, asker: post.author, asked, state: "answered", created_at: post.at, ended_at: post.at + 40 })); });
    launch.asks.find((one) => one.asked === keyOf(phone) && one.asker === USER).state = "open";
    // Each project's board: an idea, cards ready to start, and one done.
    const task = (where, lane, title, notes, brief, extra = {}) => world.tasks.push({
      id: fixedId(`${where.name}:${title}`), project_id: where.id, title, lane, position: world.tasks.length + 1,
      notes: notes.map((text, index) => ({ text, spoken: index === 0, at: at - (notes.length - index) * 3600 })),
      brief, briefing: false, card_id: null, origin_card_id: null, problem: null, checked: false, created_at: at - 86400, updated_at: at - 3600, done_at: null, stage: null, ...extra,
    });
    task(shop, "ideas", "Share a wishlist", ["people want to send their wishlist to someone, maybe as a link"], "");
    task(shop, "todo", "Free shipping banner", ["show how much more someone needs to spend for free shipping, in the cart", "only above 30 euros in the basket"],
      "# Show how far the cart is from free shipping\n\n- In the cart, show *Add €12.50 more for free shipping* while the total is below €50.\n- Only once the basket holds €30 or more.\n- Hide it once shipping is free.\n\n**Open:** should it show in the mini cart too?");
    task(shop, "todo", "Sort reviews by newest", ["reviews should be sorted newest first by default"],
      "# Sort product reviews newest first\n\n- The reviews list on a product page starts with the newest.\n- Keep the existing sort menu, with Newest as its default.");
    task(shop, "done", "Delivery dates at checkout", ["show when the order will arrive"], "# Show a delivery date for each shipping option",
      { card_id: cards[0]?.id ?? null, done_at: at - 2 * 3600 });
    task(shop, "done", "Fix VAT rounding on discounts", ["discounted totals are off by one cent"], "# Round VAT after applying coupon discounts",
      { card_id: cards.find((c) => c.stage === "history")?.id ?? cards[0]?.id ?? null, done_at: at - 3 * 86400, archived_at: at - 2 * 86400 });
    task(phone, "ideas", "Order status widget", ["a home screen widget with the latest order's status"], "");
    task(site, "todo", "Faster hero image", ["the hero image on the home page is 2 MB, make it load faster"],
      "# Make the home page's hero image load faster\n\n- Serve it as WebP at the sizes the page uses.\n- Keep the JPEG for old browsers.");
    // The work under way on Storefront carries out board cards: one finishes, the other cannot.
    task(shop, "in_progress", "Compress product images", ["photos from the team are huge"], "# Compress product images on upload\n\n- Resize to 2000 px and save as WebP.", { card_id: running.id });
    const imagesTask = world.tasks.at(-1);
    task(shop, "in_progress", "Update the payment library", ["move to the latest payment library"], "# Update the payment library to 5.0\n\n- Fix the calls that changed.", { card_id: queued.id });
    const paymentTask = world.tasks.at(-1);
    // The Director's two cards, each carried out by an agent of its own: one is through, the other has its plan with it.
    const filtering = cards.find((one) => one.title === "Filter orders by date");
    task(admin, "in_progress", "Export orders as a spreadsheet", ["the team wants to download the orders table as a spreadsheet"],
      "# Export orders as a spreadsheet\n\n- An *Export* button above the orders table.\n- It downloads what the filters show, as CSV.",
      { card_id: exporting.id, origin_card_id: directing.id });
    task(admin, "done", "Filter orders by date", ["let us pick the days the orders table shows"],
      "# Filter orders by date\n\n- The orders table gets a From and a To date.\n- The export follows them too.",
      { card_id: filtering.id, origin_card_id: directing.id, updated_at: filtering.updated_at, done_at: filtering.updated_at });
    task(admin, "todo", "Export as Excel too", ["the export should offer xlsx next to csv"], "# Offer the orders export as Excel too\n\n- An *Excel* choice next to CSV in the export menu.\n- Same columns and filters as the CSV.");
    // What the Director leaves to the user stays open while it works on: one answered in a word, and one about a card.
    // One was settled as they talked.
    const excel = world.tasks.at(-1);
    const decision = (question, options, extra) => ({ id: `decision-${newId()}`, question, options: options.map(([label, description]) => ({ label, description })), ...extra });
    directing.decisions = [
      decision("Which database should the order reports read from?", [["Postgres", "The shop's orders are there already"], ["SQLite", "One file, with nothing to run"]], { created_at: at - 4000 }),
      decision("Which columns should the Excel export have?", [["The same columns as the CSV", "One list to keep right"], ["Whatever the user ticks", "A list of columns before each export"]],
        { card: { id: excel.id, title: excel.title }, waits: "Its brief, and the help page", created_at: at - 3600 }),
    ];
    world.decided.push({ ...decision("Who may export the orders?", [["Admins only", "As with refunds"], ["Everyone who sees the orders", ""]], { created_at: at - 4800 }),
      project_id: admin.id, answer: "Admins and the support team", how: "words", by: OWNER, settled_at: at - 4500 });
    // On a schedule: one the user approved, which runs every weekday morning, and one paused.
    const zone = (() => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"; } catch { return "UTC"; } })();
    const summary = { repeat: "days", days: ["mon", "tue", "wed", "thu", "fri"], at: "07:30", zone };
    task(shop, "scheduled", "Morning sales summary", ["every weekday morning, tell me how yesterday's sales went"],
      "# Sum up yesterday's sales\n\n- Orders, revenue and the three best-selling products of yesterday.\n- Say it in two sentences.",
      { schedule: summary, approved: true, paused: false, next_at: nextRunOf(summary, at), last_at: at - 86400 });
    const links = { repeat: "every", hours: 6, zone };
    task(site, "scheduled", "Check for broken links", ["look for broken links on the site now and then"],
      "# Check the site for broken links\n\n- Follow every link on the live site.\n- List the broken ones with the page they are on.",
      { schedule: links, approved: false, paused: true, next_at: null });
    // What became of the secrets the agents asked for earlier today, as the machines log it.
    logUse(world, running, "CDN_API_KEY", "handed_over", "", "Claude Code", now() - 2 * 3600, 3);
    logUse(world, running, "CDN_API_KEY", "used", "", "Claude Code", now() - 2 * 3600 - 20);
    logUse(world, exporting, "ORDERS_API_TOKEN", "denied", "", "in the App", now() - 5 * 3600);
    logUse(world, exporting, "ORDERS_API_TOKEN", "asked", "look at the orders table", "Claude Code", now() - 5 * 3600 - 40);
    // One Always that still holds, under Allowed now, which the reviewer can take back.
    logUse(world, running, "IMAGE_CDN_TOKEN", "allowed_conversation", "", "in the App", now() - 40 * 60);
    grant(world, running, "IMAGE_CDN_TOKEN", "conversation", now() - 40 * 60);
    // The work under way carries on by itself, so Home can be seen moving. Two agents say lines close
    // together; the demo's machines have no voice, so they are read.
    later(world, running, 18, () => add(running, "said", "The images resize on upload now. Running the tests."));
    later(world, notifications, 20, () => {
      add(notifications, "said", "I need to install the notifications package. It's waiting for your Allow.");
      ask(notifications, { kind: "permission", action: "Run npx expo install expo-notifications" });
    });
    // A Tell me secret is logged as it is used, and an Ask me one waits under Decisions for Allow, even with auto-approve.
    later(world, running, 25, () => { logUse(world, running, "CDN_API_KEY", "used", "", "Claude Code"); logUse(world, running, "CDN_API_KEY", "handed_over", "", "Claude Code"); });
    // The Director proceeds its agent's plan itself, unless the user did first, and the work goes ahead as the Director's.
    later(world, exporting, 28, () => {
      if (exporting.ask?.id !== exportAsk.id) return;
      add(exporting, "note", "Proceeded by Admin Dashboard Director");
      Object.assign(exporting, { stage: "running", ask: null, proceeded: true });
      // Told to the Director as it is now: its conversation may have been moved to History for a fresh one meanwhile.
      add(find(exporting.spawned_by), "note", "The plan you proceeded for the agent on \u201cExport orders as a spreadsheet\u201d is under way.");
    });
    later(world, exporting, 32, () => {
      add(exporting, "said", "To test the export on real orders I need the orders API token. It's waiting for your Allow.");
      logUse(world, exporting, "ORDERS_API_TOKEN", "asked", "read a few real orders to test the export", "Claude Code");
      ask(exporting, { kind: "permission", action: "Use ORDERS_API_TOKEN: read a few real orders to test the export", secret: "ORDERS_API_TOKEN" });
    });
    later(world, running, 40, () => { finish(running, finished()); endTask(world, imagesTask, "done"); });
    later(world, queued, 75, () => {
      const problem = "Two refund tests fail with version 5.0, so nothing was committed.";
      add(queued, "system", problem);
      Object.assign(queued, { stage: "your_turn", ask: null, proceeded: false });
      endTask(world, paymentTask, "unfinished", problem);
    });
    later(world, searching, 30, () => ask(searching, { kind: "plan", plan: "Search runs one query per product to fetch its price. Fetching the prices with the products, in one query, brings it under 200 ms.\n\n## Change\n- `search/query.ts` joins the prices.\n- A test that counts the queries." }));
    return world;
  }

  // ---- rooms ---------------------------------------------------------------------

  const USER = "00000000-0000-0000-0000-000000000000/00000000-0000-0000-0000-000000000000";
  function keyOf(project) {
    return project ? `${project.machine_id}/${project.id}` : USER;
  }

  function findRoom(id) {
    const room = world.rooms.find((candidate) => candidate.id === id);
    if (!room) throw "this machine is not in that room";
    return room;
  }

  /** A room as the App reads it, merged from its machines. The demo's machines never disagree. */
  function roomView(room) {
    const members = room.members.map((where, index) => ({
      machine_id: where.machine_id, project_id: where.id, machine_name: machineOf(where.machine_id)?.name ?? "", project_name: where.name,
      handle: where.name, keys: { signing: "", sealing: "" }, index,
    }));
    const record = { room: { id: room.id, version: room.version, name: room.name, owner: OWNER, signed_by: world.app, apps: [], members, closed: room.closed }, signature: "" };
    const states = room.members.filter((where) => machineOf(where.machine_id)?.online).map((where) => {
      const plan = [...room.posts].reverse().find((post) => post.kind === "plan" && post.author === keyOf(where) && room.asks.some((one) => one.asked === keyOf(where) && one.state === "open"));
      return { member: keyOf(where), card_id: null, state: room.working[where.id] ? "working" : plan ? "waiting" : "ready", waiting: plan ? "plan" : null, plan: plan?.text ?? null };
    });
    const reach = room.members.filter((where) => !machineOf(where.machine_id)?.online).map((where) => ({ machine_id: where.machine_id, problem: `${machineOf(where.machine_id)?.name} is not answering on this network, and the Task Hub has not heard from it.` }));
    const last = room.posts.reduce((latest, post) => Math.max(latest, post.at), 0);
    return copy({ id: room.id, version: room.version, name: room.name, closed: room.closed, record, last_post_at: last, posts: room.posts, asks: room.asks, members: states, reach, answered: [] });
  }

  /** The user's post: the agents it asks answer by themselves, Storefront after asking Mobile App first. */
  async function roomPost({ roomId, text, to, transcribed, stop, pictures, files }) {
    const room = findRoom(roomId);
    if (room.closed) throw "This room is closed.";
    const kept = [];
    for (const picture of pictures ?? []) kept.push((await keepSent(room.id, picture)).id);
    const keptFiles = [];
    for (const file of files ?? []) {
      const { id, name } = await keepFile(room.id, file);
      keptFiles.push({ id, name });
    }
    const post = { id: newId(), kind: stop ? "stop" : "message", author: USER, to: stop ? [] : [...to], text: stop ? "" : text, transcribed: Boolean(transcribed), chain: [USER], answers: [], ending: null, at: now(), ...(kept.length ? { pictures: [...new Set(kept)] } : {}), ...(keptFiles.length ? { files: keptFiles.filter((file, index) => keptFiles.findIndex((one) => one.id === file.id) === index) } : {}) };
    room.posts.push(post);
    if (stop) {
      room.asks.filter((one) => one.state === "open").forEach((one) => { one.state = "stopped"; });
      room.working = {};
      changed();
      return { id: post.id };
    }
    for (const key of post.to) {
      const where = room.members.find((candidate) => keyOf(candidate) === key);
      if (!where) continue;
      room.asks.push({ post_id: post.id, asker: USER, asked: key, state: "open", created_at: now(), ended_at: null });
      if (!machineOf(where.machine_id)?.online) continue;
      room.working[where.id] = true;
      const answer = () => {
        room.posts.push({ id: newId(), kind: "answer", author: key, to: [USER], text: `Checked: ${plain(text).replace(/[.?!]+$/, "").toLowerCase()}. Nothing needs changing.`, transcribed: false, chain: [], answers: [post.id], ending: null, at: now() });
        const asked = room.asks.find((one) => one.post_id === post.id && one.asked === key);
        Object.assign(asked, { state: "answered", ended_at: now() });
        delete room.working[where.id];
        changed();
      };
      const other = room.members.find((candidate) => candidate !== where && machineOf(candidate.machine_id)?.online);
      if (where.name === "Storefront" && other) {
        setTimeout(() => {
          const ask = { id: newId(), kind: "ask", author: key, to: [keyOf(other)], text: "Does your side do anything different here?", transcribed: false, chain: [USER, key], answers: [], ending: null, at: now() };
          room.posts.push(ask);
          room.asks.push({ post_id: ask.id, asker: key, asked: keyOf(other), state: "open", created_at: now(), ended_at: null });
          changed();
          setTimeout(() => {
            room.posts.push({ id: newId(), kind: "answer", author: keyOf(other), to: [key], text: "No, it works the same way here.", transcribed: false, chain: [], answers: [ask.id], ending: null, at: now() });
            Object.assign(room.asks.find((one) => one.post_id === ask.id), { state: "answered", ended_at: now() });
            changed();
            setTimeout(answer, 1500);
          }, 2000);
        }, 1500);
      } else {
        setTimeout(answer, 2500);
      }
    }
    changed();
    return { id: post.id, ...(kept.length ? { pictures: kept } : {}), ...(keptFiles.length ? { files: keptFiles } : {}) };
  }

  function roomSave({ roomId, name, members, closed }) {
    const chosen = members.map((seat) => project(seat.project_id));
    if (roomId) {
      const room = findRoom(roomId);
      Object.assign(room, { name, closed, version: room.version + 1, members: closed ? room.members : chosen });
      if (closed) room.asks.filter((one) => one.state === "open").forEach((one) => { one.state = "failed"; });
      changed();
      return { room: roomView(room).record, unreached: [] };
    }
    const room = { id: newId(), version: 1, name, closed: false, members: chosen, posts: [], asks: [], working: {} };
    world.rooms.push(room);
    const away = chosen.filter((where) => !machineOf(where.machine_id)?.online).map((where) => machineOf(where.machine_id)?.name);
    return { room: roomView(room).record, unreached: [...new Set(away)] };
  }

  // ---- what the agents answer -------------------------------------------------------

  function finished() {
    return "Done. The change is in place and covered by new tests, and the whole test suite passes.\n\nShall I commit this?";
  }

  /** A plan for a change: a heading naming the work, then what will change, as the agents are asked to write one. */
  function planFor(asked) {
    const said = plain(asked).replace(/\s+/g, " ").replace(/[.!?]+$/, "");
    const heading = said.split(" ").slice(0, 5).join(" ");
    return `# ${heading.charAt(0).toUpperCase()}${heading.slice(1)}\n\nI'll make this change: ${said.charAt(0).toLowerCase()}${said.slice(1)}.\nThe code it touches is in one module, with tests beside it.\nThe project's tests run before and after.\n\n## Change\n- The module that handles it, and its tests.\n\n## Check\nThe whole test suite.`;
  }

  const CHANGE = /\b(add|change|make|fix|update|remove|create|show|rename|move|write)\b/i;

  /** The few words an agent says at once to a spoken message, before it looks into it. */
  function filler(said) {
    const text = plain(said);
    if (CHANGE.test(text)) return "On it. I'll put a plan together.";
    return text.endsWith("?") ? "Good question. Checking that now." : "Got it, one moment.";
  }

  /** What a Director says to words about one of its decisions: those that settle it are recorded, and a question leaves it open. */
  function talkOver(card, one, said) {
    const words = /^(?:let's |please )?(?:go with|pick|take|use) (.+?)[.!]*$/i.exec(plain(said))?.[1];
    if (words) {
      const answer = one.options.find((option) => option.label.toLowerCase() === words.toLowerCase())?.label ?? words;
      decide(card, one.id, answer, "words");
      add(card, "note", `Decided: \u201c${one.question}\u201d ${answer}.`);
      if (listening(said)) add(card, "said", `${answer} it is. I've written that down.`);
      return finish(card, `${answer} it is. I've written that down, and what waited on it goes ahead.`);
    }
    const [first] = one.options;
    if (listening(said)) add(card, "said", `I'd go with ${first.label}. It stays open until you decide.`);
    return finish(card, `I'd go with **${first.label}**: ${first.description.charAt(0).toLowerCase()}${first.description.slice(1)}. It can be changed later, at the price of some rework.\n\nIt stays open until you decide.`);
  }

  /** What an agent says to a message: a plan for a change, a commit when told to, or what it found. */
  function respond(card, said, about) {
    const text = plain(said);
    // One of the concepts on its whiteboard, picked.
    const picked = /^picked (\d+)(?::\s*(.+))?/i.exec(text);
    // A Director builds nothing itself: what is picked goes on the board as a card.
    if (picked && card.role === "director") return finish(card, `Going with ${picked[1]}${picked[2] ? `, ${picked[2].toLowerCase()}` : ""}. Shall I put that on the board as a card?`);
    // What is on screen need not be what the words are about: a change asked for is one, whichever decision is there.
    const open = card.decisions?.find((one) => one.id === about);
    if (open && !CHANGE.test(text)) return talkOver(card, open, said);
    // A Director carries out nothing itself: a change is cards on the board, handed to agents of its own.
    if (card.role === "director") {
      if (listening(said)) add(card, "said", CHANGE.test(text) ? "I'll write that up as cards and hand them to agents, one at a time. I'll tell you when they're through." : "Here's what I know. The details are on your screen.");
      return finish(card, CHANGE.test(text)
        ? "I'll put that on the board as cards and hand them to agents of mine, one at a time. Each goes to review when its agent is done, and I'll tell you when they're through."
        : "From my notes and the code:\n\n- the checkout and its coupon check are in one module, with tests beside it\n- nothing on the board touches it right now\n\nNothing in the project has changed.");
    }
    if (picked) return finish(card, `Going with ${picked[1]}${picked[2] ? `, ${picked[2].toLowerCase()}` : ""}. Shall I build it?`);
    // Spoken to, it answers aloud too, in a sentence or two.
    if (listening(said)) {
      add(card, "said", CHANGE.test(text) ? "Here's my plan. Proceed when it reads right." : "Here's what I found. The details are on your screen.");
    }
    if (/\b(yes|commit|go ahead|please do|do it|make that change)\b/i.test(text) && card.messages.some((message) => message.role === "project_agent")) {
      if (card.proceeded) return finish(card, `Committed on \`main\` as \`${newId().slice(0, 7)}\`.`);
      return ask(card, { kind: "plan", plan: planFor(lastAgentWords(card) || text) });
    }
    if (CHANGE.test(text)) {
      return ask(card, { kind: "plan", plan: planFor(text) });
    }
    return finish(card, "Here is what I found:\n\n- the code this touches is in one module, with tests beside it\n- nothing else in the project depends on it\n\nNothing in the project has changed.");
  }

  function lastAgentWords(card) {
    return card.messages.findLast((message) => message.role === "project_agent")?.text.split("\n")[0] ?? "";
  }

  // What the agents at work are doing, a step at a time, as a machine tells it when asked.
  const STEPS = {
    "Compress product images on upload": ["Reading src/upload/images.ts", "Running npm install sharp", "Editing src/upload/images.ts",
      "Writing src/upload/resize.test.ts", "Running npm test -- resize", "Editing src/upload/images.ts", "Running npm test"],
    "Push notifications when an order ships": ["Reading src/notifications/index.ts", "Searching for shipped", "Reading src/api/orders.ts",
      "Running npx expo install --check", "Reading app.json"],
    "Speed up the product page": ["Reading src/pages/product.tsx", "Running npm run build", "Editing src/components/Gallery.tsx",
      "Running npx lighthouse http://localhost:3000/p/42", "Editing src/components/Gallery.tsx"],
  };
  const SOME_STEPS = ["Reading src/index.ts", "Searching for TODO", "Thinking", "Reading src/index.test.ts", "Running npm test"];
  const STEP_SECONDS = 7;

  /** The step under way since `started`, and the two before it. */
  function stepsOf(script, started) {
    const count = Math.floor(Math.max(0, now() - started) / STEP_SECONDS);
    const steps = [];
    for (let step = Math.max(0, count - 2); step <= count; step++) steps.push({ text: script[step % script.length], at: started + step * STEP_SECONDS });
    return steps;
  }

  /** What is left of each program's plan on the machine that is on, as if read just now. */
  function usage() {
    const at = now();
    const [WEEK, HOURS] = [10080, 300];
    const limit = (name, minutes, left, hours) => ({ name, minutes, whole: !name, left, resets_at: hours ? at + hours * 3600 : null });
    const plans = {
      claude: { account: "c1a0de00c1a0de00", windows: [limit(null, WEEK, 68, 76), limit("Fable", WEEK, 54, 76)] },
      codex: { account: "c0de0000c0de0000", windows: [limit(null, HOURS, 82, 3), limit(null, WEEK, 22, 50)] },
      agy: { account: null, windows: [limit(null, WEEK, 45, 101), limit(null, HOURS, 70, 2), limit("Claude and GPT models", WEEK, 100), limit("Claude and GPT models", HOURS, 100)] },
    };
    return world.machines.filter((machine) => machine.online).flatMap((machine) => machine.offered.map((harness) => (
      { harness, machine_id: machine.id, machine_name: machine.name, read_at: at, failed: false, refreshing: false, ...plans[harness] })));
  }

  function activity() {
    const at = now();
    const online = (where) => machineOf(where.machine_id)?.online;
    const item = (where, extra) => ({
      project_id: where.id, project_name: where.name, harness: where.harness, machine_id: where.machine_id, machine_name: machineOf(where.machine_id).name,
      card_id: null, session_id: null, title: null, working: true, now: at, ...extra,
    });
    // A turn begins once, however often its conversation changes while it runs.
    for (const card of world.cards) card.turnStarted = card.stage === "running" ? card.turnStarted ?? card.updated_at : null;
    const runs = world.cards.filter((card) => card.stage === "running" && online(project(card.project_id)))
      .map((card) => item(project(card.project_id), {
        source: "run", card_id: card.id, started_at: card.turnStarted, steps: stepsOf(STEPS[card.title] ?? SOME_STEPS, card.turnStarted),
        effort: card.last_effort, helpers: card.helpers,
        // Carrying out approved work, as a machine says from Proceed until the work is done.
        carrying: Boolean(card.proceeded),
      }));
    const terminals = world.sessions.filter((session) => session.live && online(project(session.project_id)))
      .map((session) => item(project(session.project_id), {
        source: "terminal", session_id: session.id, card_id: session.card_id, title: session.title, started_at: session.updated_at, effort: session.effort,
        steps: stepsOf(STEPS[session.title] ?? SOME_STEPS, session.updated_at),
      }));
    return [...runs, ...terminals];
  }

  // ---- the native side, as the page sees it --------------------------------------------

  let world = null;
  // The made-up machines and Task Hub say they are the same version as the App showing them.
  let version = "";

  function open() {
    world = makeWorld();
    try { localStorage.setItem(REMEMBERED, "1"); } catch {}
  }

  function close() {
    world = null;
    try { localStorage.removeItem(REMEMBERED); } catch {}
  }

  try { if (localStorage.getItem(REMEMBERED) === "1") world = makeWorld(); } catch {}

  /** Tells the page to look again, as a machine's note does. */
  function changed() {
    if (typeof loadAll === "function" && world && state.session?.demo) loadAll();
  }

  /** A step of an agent's work, taken only if the conversation is still doing the same work. */
  function later(inWorld, card, seconds, step) {
    const instruction = card.current_instruction;
    setTimeout(() => {
      if (world !== inWorld || card.current_instruction !== instruction) return;
      step();
      card.updated_at = now();
      changed();
    }, seconds * 1000);
  }

  /** A permission the user gave that still holds, as a machine lists it under Allowed now. */
  function grant(inWorld, card, name, lasts, at = now()) {
    const where = inWorld.projects.find((candidate) => candidate.id === card.project_id);
    const machine = inWorld.machines.find((candidate) => candidate.id === where.machine_id);
    inWorld.grants = inWorld.grants.filter((one) => !(one.card_id === card.id && one.name === name));
    inWorld.grants.push({ card_id: card.id, title: card.title, project_id: where.id, project_name: where.name, name, lasts, at, by: "in the App", agent: "Claude Code", machine_id: machine.id, machine_name: machine.name });
  }

  /** A row of a machine's secrets' log, newest first. */
  function logUse(inWorld, card, name, what, why, by, at = now(), count = 1) {
    const where = inWorld.projects.find((candidate) => candidate.id === card.project_id);
    const machine = inWorld.machines.find((candidate) => candidate.id === where.machine_id);
    inWorld.uses.unshift({ at, name, project_id: where.id, project_name: where.name, card_id: card.id, what, why, by, count, machine_id: machine.id, machine_name: machine.name });
    inWorld.uses.sort((a, b) => b.at - a.at);
  }

  function add(card, role, text, queued = false) {
    card.messages.push({ role, text, queued, created_at: now() });
  }

  /** The agent's turn ends with what it says. */
  function finish(card, text) {
    add(card, "project_agent", text);
    // What was allowed for the turn ends with it.
    world.grants = world.grants.filter((one) => !(one.card_id === card.id && one.lasts === "turn"));
    card.messages.forEach((message) => { message.queued = false; });
    Object.assign(card, { stage: "your_turn", ask: null, proceeded: false, session_id: card.session_id ?? newId() });
  }

  /** The agent waits for the user in the middle of its turn. A plan is its own words, so it stays in the conversation. */
  function ask(card, waits) {
    // With auto-approve on, what it asks to run just runs.
    if (waits.kind === "permission" && !waits.secret && world.projects.find((project) => project.id === card.project_id)?.access === "full_access") {
      later(world, card, 6, () => finish(card, finished()));
      return;
    }
    if (waits.kind === "plan") add(card, "project_agent", waits.plan);
    card.messages.forEach((message) => { message.queued = false; });
    Object.assign(card, { stage: "your_turn", ask: { id: newId(), ...waits }, session_id: card.session_id ?? newId() });
  }

  const machineOf = (id) => world.machines.find((machine) => machine.id === id);
  const lastSeen = (machine) => (machine?.online ? now() - 3 : machine?.last_seen ?? 0);

  function find(id) {
    const card = world.cards.find((candidate) => candidate.id === id);
    if (!card) throw "card not found";
    return card;
  }

  function project(id) {
    const found = world.projects.find((candidate) => candidate.id === id);
    if (!found) throw "project not found";
    return found;
  }

  /** A machine that is off cannot be asked to change anything, as in the real App. */
  function reachable(machineId) {
    const machine = machineOf(machineId);
    if (!machine?.online) throw `${machine?.name ?? "The machine"} is not answering.`;
  }

  /**
   * As a machine numbers a project's agents: the lowest number free among its open conversations, a room's left out,
   * kept while it is open. One gone to History gives its number up.
   */
  function numberAgent(card) {
    if (card.stage === "history" || card.room_id || card.role) { card.number = null; return; }
    if (card.number) return;
    const taken = new Set(world.cards.filter((other) => other !== card && other.project_id === card.project_id && other.stage !== "history" && !other.room_id).map((other) => other.number));
    let number = 1;
    while (taken.has(number)) number += 1;
    card.number = number;
  }

  function cardView(card) {
    numberAgent(card);
    const { messages, proceeded, turnStarted, helpers, ask_with, ask_with_id, replaced_by, decisions, ...view } = card;
    const machine = machineOf(card.machine_id);
    // A plan held for its Director, as a machine says it, only while that plan waits.
    if (ask_with && card.ask?.id === ask_with_id) view.ask_with = ask_with;
    // What an agent of a Director's waits for once its card is done, only while it is at rest.
    if (card.stage !== "your_turn" || card.ask) delete view.waits_for;
    // A Director says whether a newer conversation took this one's place.
    if (card.role === "director") view.replaced = Boolean(replaced_by);
    // Its open decisions are on the project's current one alone, and on none while it is switched off.
    if (directorOf(card.project_id) === card) view.decisions = decisions ?? [];
    // As a machine says it: the agent program its session is in once it has one, else its project's.
    const harness = ((card.session_id || card.role) && card.harness) || project(card.project_id).harness;
    // An agent a Director started says so, as a machine says it, and one with a board card says which.
    const directed = Boolean(card.spawned_by) && world.cards.find((other) => other.id === card.spawned_by)?.role === "director";
    const task = taskLink(card, directed);
    const says = { ...(directed ? { director_agent: true } : {}), ...(task ? { task } : {}) };
    // Its machine keeps whiteboards, and pictures and files sent with a message, as a new enough one says.
    return copy({ ...view, ...says, harness, number: card.number ?? null, name: card.name ?? null, machine_name: machine?.name ?? "", machine_last_seen: lastSeen(machine), whiteboard: !card.room_id, pictures: true, files: true,
      last_agent_message: messages.findLast((message) => message.role === "project_agent")?.text ?? null, task_end: taskEnd(card) });
  }

  /** How the board work a conversation carries out last ended: done, unfinished or open, with the cards that ended together. */
  function taskEnd(card) {
    const ended = world.tasks.filter((one) => one.card_id === card.id && !one.archived_at && one.ended).sort((a, b) => b.ended_at - a.ended_at || a.position - b.position);
    const last = ended[0];
    if (!last) return null;
    const together = ended.filter((one) => one.ended === last.ended && one.ended_at === last.ended_at).length;
    return { at: last.ended_at, how: last.ended, title: last.title, more: together - 1, problem: last.problem ?? null };
  }

  /**
   * The board card a conversation works on, as its machine says it: the first of its cards in In progress, and for an
   * agent a Director started its card in any column, the one changed last. `more` counts its others in In progress.
   */
  function taskLink(card, directed) {
    const atWork = (one) => one.lane === "in_progress" && !one.archived_at;
    const own = world.tasks.filter((one) => one.card_id === card.id && (directed || atWork(one)));
    const [first] = [...own].sort((a, b) => atWork(b) - atWork(a) || (atWork(a) ? a.position - b.position : b.updated_at - a.updated_at));
    return first ? { id: first.id, title: first.title, lane: first.lane, more: own.filter((one) => one !== first && atWork(one)).length } : null;
  }

  /** A started board card's work ended, as the machine marks it: moved to Done, back to To do with the problem, or left open. */
  function endTask(inWorld, one, how, problem = null) {
    if (world !== inWorld) return;
    const moved = how === "done" ? { lane: "done", done_at: now(), problem: null } : how === "unfinished" ? { lane: "todo", problem } : {};
    Object.assign(one, moved, { ended: how, ended_at: now(), updated_at: now() });
  }

  /** An agent is through with its work: its board cards in In progress go to Done. */
  function workDone(card) {
    for (const one of world.tasks.filter((task) => task.card_id === card.id && task.lane === "in_progress")) endTask(world, one, "done");
  }

  // The made-up machines take voice messages, so Record works as it does with a real one.
  const detail = (card) => {
    const tasks = world.tasks.filter((one) => one.card_id === card.id).sort((a, b) => a.position - b.position).map(taskView);
    return { card: cardView(card), messages: copy(card.messages), voice_messages: true, tasks };
  };
  /** What the cards in Next say together, which the user signs, as the machine writes it. */
  const startText = (tasks) => tasks.length === 1 ? tasks[0].brief.trim()
    : [`Carry out these ${tasks.length} cards together, as one task.`, ...tasks.map((one, index) => `## ${index + 1}. ${one.title.trim()}\n\n${one.brief.trim()}`)].join("\n\n");
  const nextOf = (projectId) => world.tasks.filter((one) => one.project_id === projectId && one.lane === "next" && !one.archived_at).sort((a, b) => a.position - b.position);
  const startable = (projectId, next) => {
    if (project(projectId).next_locked) throw "Next is locked for this project";
    if (!next.length) throw "put the cards to start in Next first";
    if (next.some((one) => one.briefing)) throw "a brief in Next is being written; start once it is done";
    const bare = next.find((one) => !one.brief.trim());
    if (bare) throw `“${bare.title}” has no brief yet; brief it first`;
  };
  /** A plan proceeded in a conversation is that conversation's work on the board, in In progress, named after the plan's first line, unless it carries out a card there already. */
  const addProceeded = (card, plan) => {
    if (world.tasks.some((one) => one.card_id === card.id && one.lane === "in_progress")) return;
    const at = now();
    const one = { id: newId(), project_id: card.project_id, title: planTitle(plan, card.title), lane: "in_progress", position: Math.max(0, ...world.tasks.map((other) => other.position)) + 1,
      notes: [], brief: plan, briefing: false, card_id: card.id, origin_card_id: card.id, problem: null, created_at: at, updated_at: at, done_at: null, archived_at: null };
    world.tasks.push(one);
  };
  const findTask = (id) => world.tasks.find((one) => one.id === id) ?? (() => { throw "that card is no longer on the board"; })();
  const taskView = (one) => {
    const card = world.cards.find((candidate) => candidate.id === one.card_id);
    const where = world.projects.find((candidate) => candidate.id === one.project_id);
    const harness = (card?.session_id && card.harness) || where?.harness || null;
    const sessions = card ? [{ card_id: card.id, session_id: card.session_id ?? null, harness, title: card.title, stage: card.stage, outcome: card.outcome ?? null, linked_at: one.done_at ?? one.updated_at }] : [];
    return {
      schedule: null, approved: false, paused: false, next_at: null, last_at: null, schedule_of: null, archived_at: null,
      ...copy(one), stage: card?.stage ?? null, session_id: card?.session_id ?? null, harness, project_name: where?.name ?? null, sessions,
    };
  };
  /** The demo's machine writes a brief from the notes a moment later, as Opus would. */
  function briefLater(one) {
    one.briefing = true;
    const inWorld = world;
    setTimeout(() => {
      if (world !== inWorld) return;
      const notes = one.notes.map((note) => `- ${note.text.replace(/^./, (first) => first.toUpperCase())}.`).join("\n");
      one.brief = `# ${one.title}\n\n${notes}\n\n**Decided:** the newest note wins where they differ.`;
      one.briefing = false;
      // A brief that changed on a schedule runs only once the user presses Schedule again.
      if (one.lane === "scheduled") Object.assign(one, { approved: false, next_at: null });
      // An idea that gets its brief goes to To do.
      if (one.lane === "ideas") Object.assign(one, { lane: "todo", position: Math.max(0, ...world.tasks.map((other) => other.position)) + 1 });
      one.updated_at = now();
      changed();
    }, 2500);
  }

  /** Whether someone else is let in to a project. */
  const sharedProject = (id) => world.people.some((person) => id in person.projects);

  function projectView(found) {
    const machine = machineOf(found.machine_id);
    const cards = world.cards.filter((card) => card.project_id === found.id);
    return {
      id: found.id, name: found.name, harness: found.harness, machine_id: machine.id, machine_name: machine.name,
      last_seen: lastSeen(machine), online: machine.online, busy: cards.some((card) => card.stage === "running"), access: found.access,
      director: Boolean(found.director), next_locked: Boolean(found.next_locked), offered: [...machine.offered], ...(sharedProject(found.id) ? { shared: true } : {}),
    };
  }

  /** A project's Director as it is now, or undefined while it has none or it is switched off. */
  const directorOf = (projectId) => world.cards.find((card) => card.project_id === projectId && card.role === "director" && !card.replaced_by && card.stage !== "history");

  /** Settles one of a Director's decisions, or changes what one was settled with. Whatever the Director is doing goes on. */
  function decide(card, id, answer, how) {
    const open = card.decisions?.find((one) => one.id === id);
    const settled = world.decided.find((one) => one.id === id && one.project_id === card.project_id);
    if (!open && !settled) throw "That question was changed or taken back.";
    if (!answer?.trim()) throw "Say or pick an answer first.";
    const settling = { answer: answer.trim(), how, by: world.name ?? OWNER, settled_at: now() };
    if (open) {
      card.decisions = card.decisions.filter((one) => one !== open);
      world.decided.push({ ...open, project_id: card.project_id, ...settling });
    } else Object.assign(settled, { was: settled.answer, ...settling });
    // Newer than any read from before it. Its turn stays as it was, and so does its place among the conversations.
    card.updated_at = Math.min(card.updated_at + 1, now());
  }

  /** The decisions settled on the machines that are on, newest first, each with the Director to answer on while it is on. */
  function decided() {
    return world.decided.map((one) => ({ one, where: project(one.project_id) })).filter(({ where }) => machineOf(where.machine_id)?.online)
      .map(({ one, where }) => {
        const director = directorOf(where.id);
        return { ...copy(one), project_name: where.name, machine_name: machineOf(where.machine_id).name, ...(director ? { director: cardView(director) } : {}) };
      }).sort((a, b) => b.settled_at - a.settled_at);
  }

  /** A project's Director, switched on or off: its conversation is there while it is on, the same one each time. */
  function direct(found, on) {
    found.director = on;
    const had = world.cards.find((card) => card.project_id === found.id && card.role === "director" && !card.replaced_by);
    // Switched off, whatever it was in the middle of is over: nothing it had under way brings it back.
    if (had) Object.assign(had, { stage: on ? (had.messages.length ? "your_turn" : "drafting") : "history", ask: null, current_instruction: null, updated_at: now() });
    else if (on) newCard(found, "Director", { role: "director", harness: found.harness });
  }

  /**
   * Move to History on a Director, as its machine answers it: the conversation stays there for good, and a fresh one on
   * the same program takes its place, with the agents it started, the board cards it wrote and its open decisions.
   */
  function renewDirector(card) {
    if (card.replaced_by) throw DIRECTOR_REPLACED;
    if (card.stage === "history") throw DIRECTOR_OFF;
    if (!["your_turn", "drafting"].includes(card.stage) || card.ask) throw "stop the Project Agent before closing this";
    if (!card.messages.length) throw "This conversation is new already.";
    const fresh = newCard(project(card.project_id), "Director", { role: "director", harness: card.harness, decisions: card.decisions });
    Object.assign(card, { stage: "history", outcome: "done", current_instruction: null, replaced_by: fresh.id, decisions: [], updated_at: now() });
    for (const agent of world.cards) if (agent.spawned_by === card.id) agent.spawned_by = fresh.id;
    for (const one of world.tasks) if (one.origin_card_id === card.id && !one.archived_at) one.origin_card_id = fresh.id;
    return { ...detail(card), director: cardView(fresh) };
  }

  function sessionView(session) {
    const where = world.projects.find((candidate) => candidate.id === session.project_id);
    const machine = machineOf(where.machine_id);
    return {
      id: session.id, title: session.title, live: session.live, effort: session.effort, updated_at: session.live ? now() - 40 : session.updated_at,
      project_id: where.id, project_name: where.name, harness: where.harness, machine_id: machine.id, machine_name: machine.name, card_id: session.card_id,
    };
  }

  // The number each spoken line got, as a machine numbers its messages: rising, and the same at every read.
  let lastSpoken = 0;

  /** What agents said aloud on the machines that are on, newest first. The demo never says more than one page holds. */
  function spokenLines(asked) {
    const until = Number(asked.get("until")) || Infinity;
    const said = world.cards.filter((card) => card.kind === "task" && machineOf(card.machine_id)?.online)
      .flatMap((card) => card.messages.filter((message) => message.role === "said").map((message) => ({ card, message })))
      .sort((a, b) => a.message.created_at - b.message.created_at);
    for (const { message } of said) message.id ??= ++lastSpoken;
    return said.reverse().filter(({ card, message }) => message.created_at <= until && (!asked.has("project") || card.project_id === asked.get("project")))
      .map(({ card, message }) => ({
        id: message.id, card_id: card.id, room_id: card.room_id ?? null, project_id: card.project_id, project_name: card.project_name, machine_id: card.machine_id,
        text: message.text, lang: "en", created_at: message.created_at, more: false,
      }));
  }

  function newCard(where, title, extra = {}) {
    const card = {
      id: newId(), project_id: where.id, machine_id: where.machine_id, project_name: where.name, title, stage: "drafting",
      outcome: null, session_id: null, updated_at: now(), kind: "task", current_instruction: null, terminal: false, ask: null, proceeded: false,
      messages: [], ...extra,
    };
    world.cards.push(card);
    return card;
  }

  // ---- whiteboards ------------------------------------------------------------------

  /**
   * A conversation's whiteboard, made the first time it is read with the pictures shown in it before, numbered in order:
   * its pages, which of them is in front, and a revision that rises with every change to any. What was taken off is
   * kept by id, so a piece an undo puts back is whose it was.
   */
  function boardOf(card) {
    if (world.whiteboards[card.id]) return world.whiteboards[card.id];
    const shown = card.messages.filter((message) => message.role === "image" && !JSON.parse(message.text).whiteboard);
    const pieces = shown.map((message, index) => {
      const image = JSON.parse(message.text);
      return { id: newId(), kind: "picture", by: "agent", image: image.id, number: index + 1, caption: image.caption || image.name || "", x: index * 360, y: 0, w: 320, h: 200 };
    });
    world.whiteboards[card.id] = { rev: 1, front: 1, pages: [pieces], removed: {} };
    return world.whiteboards[card.id];
  }

  /** A page of a whiteboard as a machine answers it: the one in front, unless another is named. */
  function boardPage(board, page = board.front) {
    if (!board.pages[page - 1]) throw `The whiteboard has no page ${page}.`;
    return { rev: board.rev, page, pages: board.pages.length, front: board.front, pieces: board.pages[page - 1] };
  }

  /** The hex SHA-256 of base64 data, as a machine checks a board sent with a message. */
  async function sha256(base64) {
    const bytes = Uint8Array.from(atob(base64), (character) => character.charCodeAt(0));
    if (!crypto.subtle) return `demo${bytes.length.toString(16).padStart(60, "0")}`;
    const digest = await crypto.subtle.digest("SHA-256", bytes);
    return [...new Uint8Array(digest)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  }

  /** Keeps a picture sent in for a message with its conversation, and answers the id and the hash it goes by. */
  async function keepSent(holder, { media_type, data }) {
    if (!["image/png", "image/jpeg", "image/gif", "image/webp"].includes(media_type) || typeof data !== "string") throw "That picture could not be kept.";
    const hash = await sha256(data);
    const id = idFrom(hash);
    world.pictures[`${holder} ${id}`] = { id, card_id: holder, media_type, data, sha256: hash, sent: true };
    return { id, sha256: hash };
  }

  /** The id a hash gives what it is the hash of. */
  const idFrom = (hash) => [hash.slice(0, 8), hash.slice(8, 12), hash.slice(12, 16), hash.slice(16, 20), hash.slice(20, 32)].join("-");

  /** Keeps a text file sent in the same way. Its hash is taken over its name and its content. */
  async function keepFile(holder, { name, data }) {
    if (typeof data !== "string" || !data) throw "That file could not be kept.";
    const clean = String(name ?? "").split(/[\\/]/).pop().trim() || "file";
    const head = String.fromCharCode(...new TextEncoder().encode(`${clean}\n`));
    const hash = await sha256(btoa(head + atob(data)));
    const id = idFrom(hash);
    world.pictures[`${holder} ${id}`] = { id, card_id: holder, name: clean, data, sha256: hash, sent: true, file: true };
    return { id, sha256: hash, name: clean };
  }

  /** A file kept with a conversation or a room, for the page to open. */
  function keptFile(holder, id) {
    const kept = world.pictures[`${holder} ${id}`];
    if (!kept?.file) throw "That file is no longer on its machine.";
    return { name: kept.name, data: kept.data };
  }

  /** Where everything on a board is, together. */
  function boardBox(pieces) {
    const boxes = pieces.map((piece) => {
      if (piece.points?.length) {
        const xs = piece.points.map((point) => point[0]), ys = piece.points.map((point) => point[1]);
        return [Math.min(...xs), Math.min(...ys), Math.max(...xs), Math.max(...ys)];
      }
      return [Math.min(piece.x, piece.x + piece.w), Math.min(piece.y, piece.y + piece.h), Math.max(piece.x, piece.x + piece.w), Math.max(piece.y, piece.y + piece.h)];
    });
    if (!boxes.length) return null;
    return { left: Math.min(...boxes.map((box) => box[0])), top: Math.min(...boxes.map((box) => box[1])), right: Math.max(...boxes.map((box) => box[2])), bottom: Math.max(...boxes.map((box) => box[3])) };
  }

  /** A concept the demo's agent draws when asked for a few: a product card laid out one of three ways. */
  function conceptImage(which) {
    const canvas = document.createElement("canvas");
    [canvas.width, canvas.height] = [640, 400];
    const g = canvas.getContext("2d");
    g.fillStyle = "#f5f5f7";
    g.fillRect(0, 0, 640, 400);
    const block = (x, y, w, h, colour, radius = 14) => { g.fillStyle = colour; g.beginPath(); g.roundRect(x, y, w, h, radius); g.fill(); };
    const words = (text, x, y, size, colour = "#1d1d1f", weight = 600) => { g.fillStyle = colour; g.font = `${weight} ${size}px system-ui, sans-serif`; g.fillText(text, x, y); };
    block(40, 40, 560, 320, "#ffffff", 22);
    if (which === 0) {
      block(64, 64, 512, 170, "#d6e4f5");
      words("Wool scarf", 64, 280, 30);
      words("€39", 64, 326, 26, "#0a6de6");
      block(436, 294, 140, 44, "#0a6de6", 22);
      words("Add", 484, 324, 20, "#ffffff");
    } else if (which === 1) {
      block(64, 64, 220, 272, "#f3dccb");
      words("Wool scarf", 316, 112, 30);
      words("Soft merino, three colours", 316, 150, 18, "#6e6e73", 500);
      words("€39", 316, 220, 34, "#0a6de6");
      block(316, 268, 260, 52, "#0a6de6", 26);
      words("Add to cart", 384, 302, 20, "#ffffff");
    } else {
      block(64, 64, 512, 272, "#dbeedd");
      block(88, 88, 132, 60, "#1d1d1f", 30);
      words("€39", 118, 130, 28, "#ffffff");
      block(64, 276, 512, 60, "rgba(255,255,255,0.92)", 0);
      words("Wool scarf", 88, 316, 26);
      words("Add", 512, 316, 22, "#0a6de6");
    }
    const [head, data] = canvas.toDataURL("image/png").split(",");
    return { media_type: head.slice("data:".length).split(";")[0], data };
  }

  /**
   * The demo's agent looks at the page sent with a message and draws back on it in violet, wherever the front is by
   * then: three concepts in a row when asked for some, else a note beside what was drawn and an arrow to it.
   */
  function drawBack(card, said, page) {
    const board = boardOf(card);
    const { pieces } = boardPage(board, page);
    const box = boardBox(pieces) ?? { left: 0, top: 0, right: 400, bottom: 240 };
    const number = card.messages.filter((message) => message.role === "image" && !JSON.parse(message.text).whiteboard).length;
    if (/\b(three|3|concepts?|options|ideas|examples)\b/i.test(plain(said))) {
      const captions = ["Photo on top", "Photo beside the words", "Price on the photo"];
      captions.forEach((caption, index) => {
        const picture = { id: newId(), card_id: card.id, ...conceptImage(index) };
        world.pictures[picture.id] = picture;
        add(card, "image", JSON.stringify({ id: picture.id, name: `concept-${index + 1}.png`, caption, number: number + index + 1 }));
        pieces.push({ id: newId(), kind: "picture", by: "agent", image: picture.id, number: number + index + 1, caption, choice: true,
          x: box.left + index * 360, y: box.bottom + 90, w: 320, h: 200 });
      });
      pieces.push({ id: newId(), kind: "text", by: "agent", size: 22, text: "Three ways to lay out the product card", x: box.left, y: box.bottom + 40, w: 420, h: 29 });
      board.rev += 1;
      // A Director builds nothing itself: what is picked goes on the board as a card.
      return finish(card, `Three concepts are on the whiteboard, numbered ${number + 1} to ${number + 3}. ${card.role === "director" ? "Which one should go on the board?" : "Which one should I build?"}`);
    }
    const note = { id: newId(), kind: "text", by: "agent", size: 22, text: "Clear. I'd make this\nthe first thing people see.", x: box.right + 90, y: box.top, w: 280, h: 58 };
    const arrow = { id: newId(), kind: "arrow", by: "agent", size: 3, points: [[box.right + 80, box.top + 30], [box.right + 12, (box.top + box.bottom) / 2]] };
    pieces.push(note, arrow);
    board.rev += 1;
    return finish(card, card.role === "director" ? "I've looked at your whiteboard and added a note beside it. Shall I put that on the board as a card?" : "I've looked at your whiteboard and added a note beside it. Shall I build it that way?");
  }

  /** The screenshot the demo's agent shows: the checkout's shipping options, drawn here, as `type` where the webview can. */
  function demoImage(type = "image/png") {
    const canvas = document.createElement("canvas");
    [canvas.width, canvas.height] = [960, 600];
    const g = canvas.getContext("2d");
    g.fillStyle = "#f5f5f7";
    g.fillRect(0, 0, 960, 600);
    g.fillStyle = "#1d1d1f";
    g.font = "600 34px system-ui, sans-serif";
    g.fillText("Shipping", 80, 104);
    const options = [["Standard", "Arrives Thu 14 Nov", "Free"], ["Express", "Arrives Tue 12 Nov", "€6.90"], ["Next day", "Arrives Mon 11 Nov", "€12.50"]];
    options.forEach(([name, date, price], index) => {
      const y = 150 + index * 130;
      g.fillStyle = "#ffffff";
      g.beginPath();
      g.roundRect(80, y, 800, 104, 18);
      g.fill();
      if (index === 0) { g.strokeStyle = "#0a6de6"; g.lineWidth = 3; g.stroke(); }
      g.fillStyle = "#1d1d1f";
      g.font = "600 26px system-ui, sans-serif";
      g.fillText(name, 120, y + 46);
      g.fillStyle = "#1b9a4b";
      g.font = "500 22px system-ui, sans-serif";
      g.fillText(date, 120, y + 80);
      g.fillStyle = "#1d1d1f";
      g.font = "600 24px system-ui, sans-serif";
      g.textAlign = "right";
      g.fillText(price, 840, y + 62);
      g.textAlign = "left";
    });
    const [head, data] = canvas.toDataURL(type, 0.9).split(",");
    return { media_type: head.slice("data:".length).split(";")[0], data };
  }

  function api(method, path, body) {
    body = body ?? {};
    const [, kind, id, part, partId, partAction] = path.split("/").filter(Boolean);
    const route = [method, kind, id && ":id", part, partId && ":part", partAction].filter(Boolean).join(" ");
    const owner = { cards: () => find(id).machine_id, projects: () => project(id).machine_id }[kind];
    if (method !== "GET" && id && owner) reachable(owner());
    if (method === "GET" && kind.split("?")[0] === "spoken") return spokenLines(new URLSearchParams(kind.split("?")[1]));
    switch (route) {
      case "GET machines": return world.machines.map((machine) => ({ id: machine.id, name: machine.name, online: machine.online, last_seen: lastSeen(machine), linked_apps: [world.app], version, os: machine.os }));
      case "GET version": return { version };
      case "GET projects": return world.projects.map(projectView);
      case "GET models": return copy(MODELS);
      case "GET voices": return world.machines.flatMap((machine) => (typeof VOICES !== "undefined" ? VOICES : []).map(([id, label]) => ({ id, label, custom: false, resting: false, machine_id: machine.id })));
      case "GET cards": return world.cards.filter((card) => card.kind === "task").sort((a, b) => b.updated_at - a.updated_at).map(cardView);
      case "GET sessions": return world.sessions.map(sessionView).sort((a, b) => b.updated_at - a.updated_at);
      case "GET activity": return activity();
      case "GET usage": case "GET usage?refresh=1": return usage();
      case "GET rooms": return world.rooms.map(roomView).map(({ posts, asks, members, reach, answered, ...listed }) => listed);
      case "GET rooms :id": return roomView(findRoom(id));
      case "GET decisions": return decided();
      case "GET secret-uses": return copy(world.uses);
      case "GET secret-grants": return copy(world.grants);
      // Each machine answers for its own: a machine that is off is not listed.
      case "GET scheduled": return world.tasks.filter((one) => one.lane === "scheduled" && !one.archived_at && machineOf(project(one.project_id).machine_id)?.online).map(taskView)
        .sort((a, b) => (a.next_at === null) - (b.next_at === null) || (a.next_at ?? 0) - (b.next_at ?? 0) || a.paused - b.paused || a.position - b.position);
      case "GET tasks :id": if (id === "history") return world.tasks.filter((one) => (one.archived_at || one.lane === "done") && machineOf(project(one.project_id).machine_id)?.online).map(taskView)
        .sort((a, b) => (b.done_at || b.archived_at || b.updated_at || 0) - (a.done_at || a.archived_at || a.updated_at || 0));
        throw "unknown route";
      case "DELETE cards :id secret-grants :part": {
        const name = decodeURIComponent(partId);
        const held = world.grants.find((one) => one.card_id === id && one.name === name);
        if (!held) throw "That permission has already ended.";
        world.grants = world.grants.filter((one) => one !== held);
        logUse(world, find(id), name, "taken_back", "", "in the App");
        return { taken_back: name };
      }
      case "GET cards :id": return detail(find(id));
      case "GET projects :id tasks": project(id); return copy(world.tasks.filter((one) => one.project_id === id && !one.archived_at).map(taskView).sort((a, b) => a.position - b.position));
      case "GET projects :id tasks :part": if (partId === "history") { project(id); return copy(world.tasks.filter((one) => one.project_id === id && (one.archived_at || one.lane === "done")).map(taskView).sort((a, b) => (b.done_at || b.archived_at || b.updated_at || 0) - (a.done_at || a.archived_at || a.updated_at || 0))); } throw "unknown route";
      case "POST projects :id tasks": {
        const where = project(id);
        reachable(where.machine_id);
        const note = String(body.note ?? "").trim();
        const title = String(body.title ?? "").trim() || note.split("\n")[0].slice(0, 80);
        if (!title) throw "give the card a title or a note";
        const lane = body.lane === "todo" ? "todo" : "ideas";
        const made = {
          id: newId(), project_id: id, title, lane, position: Math.max(0, ...world.tasks.map((one) => one.position)) + 1,
          notes: note ? [{ text: note, spoken: Boolean(body.spoken), at: now() }] : [], brief: String(body.brief ?? ""), briefing: false,
          card_id: null, origin_card_id: body.origin_card_id ?? null, problem: null, checked: false, created_at: now(), updated_at: now(), done_at: null,
        };
        world.tasks.push(made);
        if (note && lane === "todo" && !made.brief) briefLater(made);
        return taskView(made);
      }
      case "POST projects :id tasks :part": {
        // Start readies the cards in Next: their conversation, and what the user signs.
        if (partId === "start") {
          const where = project(id);
          reachable(where.machine_id);
          const next = nextOf(id);
          startable(id, next);
          const shared = next[0].card_id && next.every((one) => one.card_id === next[0].card_id) && world.cards.find((card) => card.id === next[0].card_id);
          const running = shared && world.tasks.some((one) => one.card_id === shared.id && one.lane === "in_progress");
          const card = shared && !running ? shared : newCard(where, next.length === 1 ? next[0].title : `${next[0].title} and ${next.length - 1} more`);
          for (const one of next) one.card_id = card.id;
          return { card: cardView(card), text: startText(next) };
        }
        const one = findTask(partId);
        if (body.lane === "in_progress") throw "a card goes to In progress when Next is started";
        if (body.lane === "next" && one.lane !== "next") {
          if (one.lane === "in_progress") throw "it is running; move it to Done or To do instead";
          if (one.briefing) throw "its brief is being written; move it once it is done";
          if (!one.brief.trim()) throw "brief it first";
        }
        // A check holds only for the words it was set on, as on a machine.
        if (body.title?.trim() && body.title.trim().slice(0, 80) !== one.title) Object.assign(one, { title: body.title.trim().slice(0, 80), checked: false });
        // Times or a pause the user did not sign wait for the press again, as on a machine.
        if (body.schedule) {
          if (one.lane === "in_progress" || one.lane === "done") throw "a card that was started keeps its schedule";
          if (JSON.stringify(body.schedule) !== JSON.stringify(one.schedule)) Object.assign(one, { schedule: copy(body.schedule), approved: false, next_at: null });
        }
        if (body.paused === false) throw "press Schedule to start it again";
        if (body.paused === true) {
          if (one.lane !== "scheduled") throw "only a card on a schedule can be paused";
          Object.assign(one, { paused: true, approved: false, next_at: null });
        }
        if (body.lane === "scheduled" && one.lane !== "scheduled" && !one.schedule) throw "give it a schedule first";
        if (body.lane && body.lane !== one.lane) {
          // Started work moved to Done ended done; any other move leaves nothing to tell. A card leaves its schedule with its times kept.
          const finished = body.lane === "done" && one.lane === "in_progress";
          Object.assign(one, { lane: body.lane, done_at: body.lane === "done" ? now() : null, problem: null, ended: finished ? "done" : null, ended_at: finished ? now() : null, paused: false, approved: false, next_at: null });
        }
        if (body.run_harness !== undefined) {
          const val = String(body.run_harness ?? "").trim() || null;
          if (val !== (one.run_harness ?? null)) {
            one.run_harness = val;
            if (body.run_model === undefined) one.run_model = null;
            if (body.run_effort === undefined) one.run_effort = null;
          }
        }
        if (body.run_model !== undefined) one.run_model = String(body.run_model ?? "").trim() || null;
        if (body.run_effort !== undefined) one.run_effort = String(body.run_effort ?? "").trim() || null;
        if (typeof body.position === "number") one.position = body.position;
        one.updated_at = now();
        return taskView(one);
      }
      case "DELETE projects :id tasks :part": {
        const one = findTask(partId);
        if (!one.archived_at && one.lane === "in_progress") throw "its conversation is working on it; stop that first, or move the card to Done";
        if (body.purge) {
          world.tasks = world.tasks.filter((other) => other !== one);
        } else if (!one.archived_at) {
          Object.assign(one, { archived_at: now(), briefing: false, paused: false, approved: false, next_at: null, updated_at: now() });
        }
        return { deleted: one.id, purged: Boolean(body.purge) };
      }
      case "POST projects :id tasks :part restore": {
        const one = findTask(partId);
        if (one.archived_at) {
          const lane = ["ideas", "todo", "done"].includes(one.lane) ? one.lane : "todo";
          Object.assign(one, { archived_at: null, lane, position: Math.max(0, ...world.tasks.filter((other) => !other.archived_at).map((other) => other.position)) + 1, paused: false, approved: false, next_at: null, updated_at: now() });
        }
        return taskView(one);
      }
      case "POST projects :id tasks :part notes": {
        const one = findTask(partId);
        if (!String(body.text ?? "").trim()) throw "say something first";
        one.notes.push({ text: String(body.text).trim(), spoken: Boolean(body.spoken), at: now() });
        if (one.lane === "todo" || one.lane === "next" || one.lane === "scheduled") briefLater(one);
        return taskView(one);
      }
      case "POST projects :id tasks :part brief": briefLater(findTask(partId)); return taskView(findTask(partId));


      case "POST cards": {
        const where = project(body.project_id);
        reachable(where.machine_id);
        return cardView(newCard(where, String(body.title ?? "").trim() || "New conversation"));
      }
      case "POST cards :id name": {
        // Shown in place of its project's name and number on every App; an empty name gives those back.
        const card = find(id);
        if (card.role === "director") throw "a Director goes by its project's name";
        card.name = String(body.name ?? "").trim().slice(0, 40) || null;
        card.updated_at = now();
        return cardView(card);
      }
      case "POST cards :id close": {
        const card = find(id);
        if (card.role === "director") return renewDirector(card);
        if (!["your_turn", "drafting"].includes(card.stage) || card.ask) throw "stop the Project Agent before closing this";
        Object.assign(card, { stage: "history", outcome: "done", updated_at: now() });
        return detail(card);
      }
      case "POST cards :id terminal": throw "The demo has no terminal to open.";
      // A page of a conversation's whiteboard: the one in front, the one named, or the one a picture's number is on. Only
      // that nothing changed, when it is the same as at `since`.
      case "GET cards :id whiteboard": {
        const card = find(id);
        reachable(card.machine_id);
        const board = boardOf(card);
        if (body.picture) {
          const holding = board.pages.findIndex((pieces) => pieces.some((piece) => piece.kind === "picture" && piece.number === body.picture)) + 1;
          return copy(boardPage(board, holding || board.front));
        }
        const page = boardPage(board, body.page);
        return body.since === board.rev ? { rev: board.rev } : copy(page);
      }
      // What an App changed on a page, in order, or a new page. The last change to a piece wins, only the agent draws in
      // violet, and the page comes to the front.
      case "POST cards :id whiteboard": {
        const card = find(id);
        if (card.replaced_by) throw DIRECTOR_REPLACED;
        const board = boardOf(card);
        if (body.new) {
          if (board.pages.at(-1).length) board.pages.push([]);
          board.front = board.pages.length;
        } else {
          let { page, pieces } = boardPage(board, body.page);
          for (const op of Array.isArray(body.ops) ? body.ops : []) {
            if (op.op === "remove") {
              const gone = pieces.find((piece) => piece.id === op.id);
              if (gone) board.removed[gone.id] = gone;
              pieces = pieces.filter((piece) => piece !== gone);
            } else if (op.op === "put" && op.piece?.id) {
              const was = pieces.find((piece) => piece.id === op.piece.id);
              const piece = { ...copy(op.piece), by: (was ?? board.removed[op.piece.id])?.by ?? "you" };
              pieces = was ? pieces.map((one) => (one.id === piece.id ? piece : one)) : [...pieces, piece];
            }
          }
          board.pages[page - 1] = pieces;
          board.front = page;
        }
        board.rev += 1;
        return copy(boardPage(board));
      }
      // A picture for a message, kept on the machine under an id its content gives it.
      case "POST cards :id pictures": {
        const card = find(id);
        if (card.replaced_by) throw DIRECTOR_REPLACED;
        return keepSent(card.id, body);
      }
      // A text file for a message, kept the same way.
      case "POST cards :id files": {
        const card = find(id);
        if (card.replaced_by) throw DIRECTOR_REPLACED;
        return keepFile(card.id, body);
      }
      // A picture put on it, and a page as it goes with a message, kept on the machine. The page sent comes to the front.
      case "POST cards :id whiteboard :part": {
        const card = find(id);
        if (!["pictures", "snapshot"].includes(partId)) throw NOT_IN_DEMO;
        if (card.replaced_by) throw DIRECTOR_REPLACED;
        if (!["image/png", "image/jpeg", "image/gif", "image/webp"].includes(body.media_type) || typeof body.data !== "string") throw "That picture could not be kept.";
        const kept = { id: newId(), card_id: card.id, media_type: body.media_type, data: body.data };
        world.pictures[kept.id] = kept;
        if (partId === "pictures") return { id: kept.id };
        const board = boardOf(card);
        kept.page = boardPage(board, body.page).page;
        return sha256(body.data).then((hash) => {
          kept.sha256 = hash;
          board.front = kept.page;
          board.rev += 1;
          const { pieces, ...place } = boardPage(board);
          return { id: kept.id, sha256: hash, ...place };
        });
      }
      case "POST projects :id sessions :part continue": {
        const session = world.sessions.find((candidate) => candidate.id === partId);
        if (!session) throw "That session is no longer on the machine.";
        if (!session.card_id) {
          const card = newCard(project(id), session.title, { stage: "your_turn", session_id: session.id, harness: project(id).harness, last_effort: session.effort });
          card.messages = session.messages.map(([role, text]) => ({ role, text, queued: false, created_at: session.updated_at }));
          session.card_id = card.id;
        }
        return detail(find(session.card_id));
      }
      case "DELETE machines :id": throw "The demo keeps its machines.";
      default: throw NOT_IN_DEMO;
    }
  }

  /** What a press does in a conversation: the agent takes it, works for a moment, and answers. */
  /** The user's signed Schedule: the card runs at these times, with the brief they saw, and now too with `runNow`. */
  function scheduleTask({ machineId, taskId, brief, schedule, runNow }) {
    reachable(machineId);
    const one = findTask(taskId);
    if (one.lane === "in_progress" || one.lane === "done") throw "a card that was started cannot be put on a schedule";
    if (one.briefing) throw "its brief is being written; schedule it once it is done";
    if (!one.brief.trim()) throw "brief it first";
    if (one.brief.trim() !== String(brief ?? "").trim()) throw "its brief changed since you looked at it; look at it again, then press Schedule";
    const next = nextRunOf(schedule, now());
    if (next === null && !runNow) throw "that time has passed";
    Object.assign(one, { lane: "scheduled", schedule: copy(schedule), approved: true, paused: false, next_at: runNow ? now() : next, problem: null, updated_at: now() });
    if (runNow) runScheduled(one, next);
    changed();
    return taskView(one);
  }

  /** A scheduled card's run: a card once moves to In progress, a repeating one sends a copy there, and its agent says how it went. */
  function runScheduled(one, next) {
    const inWorld = world;
    const where = project(one.project_id);
    const card = newCard(where, one.title, { stage: "running", session_id: newId(), current_instruction: newId(), harness: where.harness });
    add(card, "reply", one.brief);
    const position = Math.max(0, ...world.tasks.map((other) => other.position)) + 1;
    const once = one.schedule.repeat === "once";
    const run = once ? one : { ...copy(one), id: newId(), notes: [], schedule: null, approved: false, paused: false, next_at: null, last_at: null, schedule_of: one.id };
    if (!once) world.tasks.push(run);
    Object.assign(run, { lane: "in_progress", position, card_id: card.id, problem: null, ended: null, ended_at: null, updated_at: now() });
    Object.assign(one, once ? { approved: false, next_at: null, last_at: now() } : { next_at: next, last_at: now() });
    later(inWorld, card, 6, () => {
      finish(card, `${one.title}: done. Yesterday brought 38 orders worth €2,140, and the wool scarf sold best.`);
      endTask(inWorld, run, "done");
    });
  }

  function instruct({ cardId, action, text = "", attachments = [] }) {
    const card = find(cardId);
    if (action !== "cancel") reachable(card.machine_id);
    // A Director carries nothing out itself, and one replaced or switched off takes nothing, as on a real machine.
    if (card.replaced_by) throw DIRECTOR_REPLACED;
    if (card.role === "director" && card.stage === "history") throw DIRECTOR_OFF;
    if (card.role === "director" && action === "proceed") throw "A Director hands work out to agents of its own and carries none out itself.";
    // Pictures, files and a whiteboard sent with the words: those kept a moment ago, by their hashes, shown on the user's side.
    const went = attachments.map((hash) => Object.values(world.pictures).find((one) => one.card_id === card.id && one.sha256 === hash));
    if (went.includes(undefined)) throw "Something sent with this message is not on the machine. Send it again.";
    const board = went.find((one) => !one.sent);
    const takes = (said) => {
      const working = card.stage === "running";
      // The user stepped in, so it stays until they put it away.
      delete card.waits_for;
      // Its agent starts in the project's agent program, which it keeps whatever the project's becomes.
      if (!card.session_id && !card.role) card.harness = project(card.project_id).harness;
      if (said) add(card, "reply", said, working);
      for (const one of went) add(card, "image", JSON.stringify({ id: one.id, name: one.file ? one.name : one.sent ? "Picture" : "Whiteboard", caption: "", whiteboard: true, ...(one.sent ? { pasted: true } : {}), ...(one.file ? { file: true } : {}) }), working);
      Object.assign(card, { current_instruction: working ? card.current_instruction : newId(), stage: working ? "running" : "queued", outcome: null, ask: null, updated_at: now() });
      if (!working) later(world, card, 1.5, () => {
        card.stage = "running";
        card.last_effort = card.agent_effort ?? world.efforts[card.harness] ?? demoEffort(card.harness);
      });
    };
    switch (action) {
      case "message": {
        if (!plain(text)) throw "say something first";
        // Which decision it is about is for the agent alone: the message is kept without that line.
        const about = ABOUT.exec(text)?.[1];
        text = text.replace(ABOUT, "");
        if (card.title === "New conversation") card.title = plain(text).split("\n")[0].slice(0, 80) || "Whiteboard";
        const working = card.stage === "running";
        takes(text.trim());
        // Said while it works: it takes the message in after its current step.
        if (working) later(world, card, 3, () => card.messages.forEach((message) => { message.queued = false; }));
        else {
          if (listening(text)) later(world, card, 1.6, () => add(card, "said", card.role === "director" ? "Looking at my notes." : filler(text)));
          later(world, card, 5, () => (board ? drawBack(card, text, board.page) : respond(card, text, about)));
        }
        break;
      }
      case "proceed": {
        const linked = world.tasks.filter((one) => one.card_id === card.id);
        if (card.ask?.kind !== "plan" && linked.length) {
          if (linked.some((one) => one.lane === "in_progress")) throw "these cards are in progress already";
          const next = nextOf(card.project_id);
          if (!next.length || next.some((one) => one.card_id !== card.id) || startText(next) !== text.trim()) throw "the cards in Next changed since you pressed Start. Press Start again.";
          startable(card.project_id, next);
          for (const one of next) Object.assign(one, { lane: "in_progress", problem: null, ended: null, ended_at: null, updated_at: now() });
          // As a machine with no limit on its agents at once: it goes ahead beside any other at work in the folder.
          add(card, "reply", text.trim());
          Object.assign(card, { stage: "running", proceeded: true, ask: null, updated_at: now() });
          later(world, card, 8, () => { finish(card, "Done. It's in place, and the tests pass."); for (const one of next) endTask(world, one, "done"); });
          break;
        }
        if (card.ask?.kind !== "plan") throw "the Project Agent is not waiting for Proceed";
        if (card.ask.plan.trim() !== text.trim()) throw "the plan has changed since you read it. Read it again.";
        addProceeded(card, text.trim());
        takes("Proceed");
        card.proceeded = true;
        later(world, card, 9, () => { finish(card, finished()); workDone(card); });
        break;
      }
      case "answer": {
        const given = JSON.parse(text);
        // One of a Director's decisions holds no turn of its, so nothing else in its conversation changes.
        if (card.role === "director" && given.ask.startsWith("decision-")) {
          decide(card, given.ask, given.answers[0]?.answer, "pick");
          return detail(card);
        }
        if (card.ask?.kind !== "question") throw "the Project Agent is not waiting for that answer";
        if (given.ask !== card.ask.id) throw "the Project Agent is not waiting for that answer";
        const chosen = given.answers.map((answer) => answer.answer || "Your call.");
        takes(chosen.join("\n"));
        later(world, card, 5, () => ask(card, { kind: "plan", plan: planFor(`${card.title}, with ${chosen.join(", ").toLowerCase()}`) }));
        break;
      }
      case "permit": {
        const given = JSON.parse(text);
        if (card.ask?.kind !== "permission" || given.ask !== card.ask.id) throw "the Project Agent is not waiting for that";
        // A secret is answered to its Bridge Service, which logs it. The conversation goes on without a word about it.
        if (card.ask.secret) {
          const name = card.ask.secret;
          logUse(world, card, name, given.allow ? (given.always ? "allowed_conversation" : "allowed_turn") : "denied", "", "in the App");
          Object.assign(card, { stage: "running", ask: null, updated_at: now() });
          if (given.allow) grant(world, card, name, given.always ? "conversation" : "turn");
          if (given.allow) later(world, card, 2, () => logUse(world, card, name, "handed_over", "", "Claude Code"));
          later(world, card, given.allow ? 9 : 3, () => {
            finish(card, given.allow ? finished() : "I couldn't get the orders API token, so I tested the export on the sample orders instead.");
            workDone(card);
          });
          break;
        }
        takes(given.allow ? (given.always ? "Always" : "Allow") : "Deny");
        later(world, card, given.allow ? 9 : 3, () => {
          finish(card, given.allow ? finished() : "Understood. I didn't run it, and nothing else has changed.");
          if (given.allow) workDone(card);
        });
        break;
      }
      case "cancel":
        if (!MOVING.includes(card.stage) && !card.ask) throw "the Project Agent is not working on this";
        if (card.ask?.secret) logUse(world, card, card.ask.secret, "withdrawn", "the user stopped the agent", "in the App");
        card.messages.forEach((message) => { message.queued = false; });
        Object.assign(card, { stage: card.session_id ? "your_turn" : "drafting", ask: null, current_instruction: null, proceeded: false, updated_at: now() });
        // Its board cards go back to To do, saying why, to be started again.
        for (const one of world.tasks.filter((task) => task.card_id === card.id && task.lane === "in_progress")) {
          Object.assign(one, { lane: "todo", problem: "It was stopped before it finished.", ended: null, ended_at: null, updated_at: now() });
        }
        break;
      default: throw "unknown action";
    }
    card.updated_at = now();
    return detail(card);
  }

  async function answer(command, args) {
    switch (command) {
      case "watch_activity": return null;
      case "session_info": {
        const outside = await native("session_info");
        version = outside.version ?? "";
        return { ...outside, demo: true, task_hub: true, app_id: world.app, paired: world.machines.map((machine) => machine.id), models: copy(world.models), efforts: copy(world.efforts), name: world.name ?? outside.name ?? "" };
      }
      // The name its made-up agents would hear, kept until the demo is left.
      case "set_name": {
        const name = String(args.name ?? "").split(/\s+/).filter(Boolean).join(" ").slice(0, 40).trim();
        if (!name) throw "Type your name first.";
        world.name = name;
        return name;
      }
      case "leave_demo": close(); return null;
      case "try_demo": return null;
      // What the device kept of its own machines is never part of the demo.
      case "kept": return null;
      case "api": return api(args.method, args.path, args.body);
      // Every image the made-up agents showed, as Files lists it, kept on this device.
      // A whiteboard sent with a message is the conversation's own, not a file.
      case "files_list": return world.cards.flatMap((card) => card.messages.filter((message) => message.role === "image" && !JSON.parse(message.text).whiteboard).map((message) => {
        const image = JSON.parse(message.text);
        return {
          id: image.id, card_id: card.id, project_name: card.project_name, machine_name: world.machines.find((machine) => machine.id === card.machine_id)?.name ?? "",
          conversation: card.title, name: image.name ?? "", caption: image.caption ?? "", created_at: message.created_at, thumb: true, display: true, display_is_original: false,
        };
      })).sort((a, b) => b.created_at - a.created_at);
      // As a machine sends them: the thumbnail and the display copy as WebP, and the original as the agent showed it.
      case "file_get": {
        if (!world.rooms.some((room) => room.id === args.card)) find(args.card);
        // Pictures on a whiteboard, those sent with a message or a post, and boards sent: as they were kept, every copy the same.
        const kept = world.pictures[`${args.card} ${args.id}`] ?? world.pictures[args.id];
        if (kept) return { media_type: kept.media_type, data: kept.data, original: true };
        if (args.id !== DEMO_IMAGE) throw "That image is no longer on its machine.";
        return args.which === "original" ? { ...demoImage(), original: true } : { ...demoImage("image/webp"), original: false };
      }
      // A text file sent with a message, or by a room's id with a post.
      case "sent_file_get": {
        if (!world.rooms.some((room) => room.id === args.card)) find(args.card);
        return keptFile(args.card, args.id);
      }
      case "send_instruction": return instruct(args);
      case "set_schedule": return scheduleTask(args);
      case "room_post": return roomPost(args);
      case "room_save": return roomSave(args);
      // Auto-approve: the made-up agents run what they ask to without asking, once a plan has had Proceed.
      case "set_access": {
        const found = world.projects.find((candidate) => candidate.id === args.projectId);
        if (!found) throw "That project is not part of the demo.";
        reachable(found.machine_id);
        found.access = args.access === "full_access" ? "full_access" : "edit_folder";
        return null;
      }
      // A project's Director: its conversation is there while it is switched on, the same one each time.
      case "set_director": {
        const found = world.projects.find((candidate) => candidate.id === args.projectId);
        if (!found) throw "That project is not part of the demo.";
        reachable(found.machine_id);
        direct(found, Boolean(args.on));
        changed();
        return null;
      }
      case "set_next_locked": {
        const found = project(args.projectId);
        reachable(found.machine_id);
        found.next_locked = args.locked;
        changed();
        return null;
      }
      // The owner's check on a board card, for the project's Director to run it.
      case "set_card_check": {
        const found = world.tasks.find((candidate) => candidate.id === args.taskId && candidate.project_id === args.projectId);
        if (!found) throw "That card is no longer on the board.";
        reachable(world.projects.find((candidate) => candidate.id === args.projectId)?.machine_id);
        if (!["ideas", "todo", "next"].includes(found.lane)) throw "That card is under way or done already.";
        found.checked = Boolean(args.checked);
        found.problem = null;
        changed();
        return null;
      }
      // Another agent for a project: its new conversations talk to it, and those begun keep theirs.
      case "set_harness": {
        const found = world.projects.find((candidate) => candidate.id === args.projectId);
        if (!found) throw "That project is not part of the demo.";
        reachable(found.machine_id);
        if (!machineOf(found.machine_id).offered.includes(args.harness)) throw `${machineOf(found.machine_id).name} does not offer that agent.`;
        found.harness = args.harness;
        return null;
      }
      case "set_model":
        if (/haiku|flash|gpt-oss/i.test(args.model)) throw "Haiku and models like it do not work on projects.";
        if (args.model) world.models[args.harness] = args.model; else delete world.models[args.harness];
        return null;
      case "set_effort":
        if (args.effort) world.efforts[args.harness] = args.effort; else delete world.efforts[args.harness];
        return null;
      // What was said is not sent anywhere, so the text is made up too.
      case "recording_start": reachable(project(args.projectId).machine_id); return 300;
      case "recording_add": return null;
      case "recording_finish": return "Also show it in the order confirmation email.";
      case "recording_cancel": return null;
      case "pair_machine": throw "The demo cannot pair machines. Leave it in Settings to pair your own.";
      // Who is let in to a machine's projects: the demo's own App, and the people invited there.
      case "people": {
        const machine = machineOf(args.machineId);
        if (!machine) throw "That machine is not part of the demo.";
        reachable(machine.id);
        if (args.pairing) return copy(world.pairing);
        const here = new Set(world.projects.filter((one) => one.machine_id === machine.id).map((one) => one.id));
        const owner = { app_id: world.app, name: world.name ?? OWNER, device: "This device", version, added_at: now() - 30 * 86400, owner: true, projects: {} };
        return copy([owner, ...world.people.filter((person) => Object.keys(person.projects).some((id) => here.has(id)))]);
      }
      // A code typed for someone: a made-up App answers it a moment later, and is let in to the projects picked.
      case "invite_person": {
        const machine = machineOf(args.machineId);
        if (!machine) throw "That machine is not part of the demo.";
        reachable(machine.id);
        if (!/^[A-Z0-9]{4}-?[A-Z0-9]{4}$/i.test(String(args.code ?? "").trim())) throw "That isn't a code from the App. It looks like D4S1-DFR4.";
        if (!Object.keys(args.projects ?? {}).length) throw "Pick a project first.";
        const name = String(args.name ?? "").trim().slice(0, 40) || "Alex";
        world.pairing = { state: "waiting" };
        setTimeout(() => {
          if (!world) return;
          world.people.push({ app_id: newId(), name, device: `${name}'s phone`, version: "demo", added_at: now(), owner: false, projects: copy(args.projects) });
          world.pairing = { state: "paired", app: name };
          changed();
        }, 1800);
        return copy(world.pairing);
      }
      // A person's projects and roles changed; with none left they are no longer paired.
      case "set_person": {
        const person = world.people.find((candidate) => candidate.app_id === args.appId);
        if (!person) throw "That App is no longer paired here.";
        reachable(args.machineId);
        if (!Object.keys(args.projects ?? {}).length) { world.people = world.people.filter((candidate) => candidate !== person); return { paired: false }; }
        person.projects = copy(args.projects);
        if (typeof args.name === "string" && args.name.trim()) person.name = args.name.trim().slice(0, 40);
        changed();
        return { paired: true };
      }
      // A code to look at. Leave the demo, in Settings, to pair a machine of your own.
      case "show_code": return { code: DEMO_CODE, expires_in: 300, state: "waiting" };
      case "code_state": return { code: DEMO_CODE, expires_in: 300, state: "waiting" };
      case "set_task_hub": throw "The demo always uses the Task Hub.";
      case "set_hub_url": throw "The demo always uses its own Task Hub.";
      // Agents' lines are said on their machines, and the demo's machines have no voice, so they stay text.
      case "voice_moved": return false;
      case "voice_speak": throw "The demo's machines do not speak.";
      // The demo's machines send no notifications, so Settings has nothing to say about them.
      case "push_register": return null;
      case "allow_nearby": return false;
      // The phone's own screen, which the demo keeps on while the user talks and gives a picture whole, as the App does.
      case "keep_awake":
      case "full_screen": return native(command, args).catch(() => null);
      case "push_opened": return null;
      // The demo shows no desktop notifications.
      case "notify": return null;
      // The demo is always of this version.
      case "update_state": return null;
      default: throw NOT_IN_DEMO;
    }
  }

  // A real answer travels to a machine and back. The page counts on that: on a
  // phone, a sheet's Back step has to land before the screen it opens is pushed.
  const TRAVEL = { session_info: 0, api: 160, files_list: 160, file_get: 160, sent_file_get: 160, send_instruction: 350, set_schedule: 350, set_access: 350, set_harness: 350, set_director: 350, set_card_check: 350, set_next_locked: 350, people: 160, invite_person: 350, set_person: 350, recording_start: 160, recording_add: 60, recording_finish: 1400, recording_cancel: 60, room_post: 300, room_save: 400 };

  window.invokeStandIn = (command, args) => {
    if (world) return new Promise((resolve) => setTimeout(resolve, TRAVEL[command] ?? 60)).then(() => answer(command, args ?? {}));
    if (command === "try_demo") {
      open();
      return Promise.resolve(null);
    }
    return native(command, args);
  };
})();
