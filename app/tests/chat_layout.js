// WebKit regression fixture for chat_layout.py. All data stays inside this test page.
(() => {
  localStorage.setItem("ui-theme", innerWidth === 1280 ? "light" : "dark");
  const delay = (ms = 250) => new Promise((resolve) => setTimeout(resolve, ms));
  const q = (sel) => document.querySelector(sel),
    button = (s) =>
      [...document.querySelectorAll("button")].find(
        (b) => b.textContent.trim() === s,
      );
  const check = (cond, msg) => {
    if (!cond) throw Error(msg);
  };
  const model = {
    name: "Test model with a long name",
    id: "test",
    provider_type: "cloud_openrouter",
    is_default: true,
    supports_tools: true,
    download_status: "ready",
  };
  const mission = {
    id: 1,
    title: "Plan a screen recording",
    user_goal: "Help",
    active_model_id: "test",
    status: "active",
  };
  const msgs = [
    { id: 1, role: "user", content: "How can I record my screen?" },
    {
      id: 2,
      role: "assistant",
      content:
        "### Screen recording\n1. Open **Screen Studio Pro**.\n2. Choose a screen.\n3. Start recording.",
    },
  ];
  let seq = 0,
    subs = {},
    callbacks = {},
    plan = null;
  const emit = (event, payload) =>
    Object.entries(subs).forEach(([id, name]) => {
      if (name === "evt://" + event)
        callbacks[id]({ payload: { missionId: 1, ...payload } });
    });
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: (event, id) => {
      delete subs[id];
    },
  };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" } },
    transformCallback: (fn) => {
      callbacks[++seq] = fn;
      return seq;
    },
    invoke: async (cmd, args) => {
      switch (cmd) {
        case "plugin:event|listen":
          subs[args.handler] = args.event;
          return args.handler;
        case "ipc_hello":
          return { version: "test", available_models: [model] };
        case "cmd_mission_list":
          return [mission];
        case "cmd_mission_list_messages":
          return msgs.slice();
        case "cmd_mission_send_prompt":
          msgs.push({ id: 3, role: "user", content: args.payload.prompt });
          return { messageId: 3 };
        case "cmd_plan_get_active":
          return plan;
        case "cmd_topology_list_apps":
          return {
            apps: [
              "Screen Studio Pro",
              "Easy Edits Pro",
              "Audio Labs Pro",
              "Net Watch Pro",
              "Agentic Tuneup Pro",
            ].map((displayName, i) => ({
              displayName,
              appId: ["ssp", "eep", "alp", "nwp", "atp"][i],
              binaryPath: "/usr/bin/app",
              classification: i ? "binary_only" : "mcp_ready",
              trusted: i === 1,
            })),
          };
        case "cmd_health_get_snapshot":
          return { state: "normal" };
        default:
          return [];
      }
    },
  };
  window.addEventListener(
    "error",
    (e) => (document.title = "FAIL " + e.message),
  );
  window.addEventListener("load", async () => {
    try {
      await delay(700);
      button("Chat").click();
      await delay(400);
      const scroll = q('[aria-label="Conversation"]'),
        field = q("textarea");
      check(!!scroll && !!field, "Missing controls");
      const y = field.getBoundingClientRect().y;
      const verify = () => {
        check(
          field.getBoundingClientRect().y === y &&
            q('[aria-label="Send message"]').getBoundingClientRect().bottom <=
              innerHeight,
          "composer moved " + field.getBoundingClientRect().y + " from " + y,
        );
        check(
          scroll.getBoundingClientRect().y > 39 &&
            scroll.getBoundingClientRect().bottom <= y,
          "conversation outside window",
        );
        check(
          scroll.scrollWidth <= scroll.clientWidth + 1,
          "horizontal overflow",
        );
        check(window.scrollY === 0, "whole window scrolled");
      };
      check(scroll.querySelector("strong"), "missing markdown");
      verify();
      Object.getOwnPropertyDescriptor(
        HTMLTextAreaElement.prototype,
        "value",
      ).set.call(field, "Show me a long reply");
      field.dispatchEvent(new Event("input", { bubbles: true }));
      await delay();
      q('[aria-label="Send message"]').click();
      await delay();
      let answer = (
        "A long response in a conversation. ".repeat(10) + "\n"
      ).repeat(22);
      emit("token/stream", { chunk: answer });
      await delay();
      verify();
      const atBottom = () =>
        Math.abs(scroll.scrollHeight - scroll.clientHeight - scroll.scrollTop) <
        4;
      check(
        scroll.scrollHeight > scroll.clientHeight + 500 && atBottom(),
        "didn't follow stream " +
          [scroll.scrollHeight, scroll.clientHeight, scroll.scrollTop],
      );
      scroll.scrollTop = 70;
      await delay();
      emit("token/stream", { chunk: "more text" });
      await delay();
      check(Math.abs(scroll.scrollTop - 70) < 3, "lost reading position");
      q('[aria-label="Jump to latest reply"]').click();
      await delay();
      check(atBottom(), "jump failed");
      answer +=
        "more text\n### Your recording\nSave the clip in **Screen Studio Pro** and import it into Easy Edits Pro.";
      msgs.push({ id: 4, role: "assistant", content: answer });
      emit("stream/finished", { content: answer, messageId: 4 });
      await delay();
      verify();
      check(
        atBottom() && scroll.textContent.includes("Your recording"),
        "completion hidden",
      );
      button("Apps").click();
      await delay();
      verify();
      check(
        atBottom(),
        "reply hidden after resize " +
          [scroll.scrollTop, scroll.scrollHeight, scroll.clientHeight],
      );
      const panel = q('[aria-label="Connected apps"]');
      check(panel.scrollWidth <= panel.clientWidth, "app panel overflowing");
      q('button[aria-label="Choose a model"]').click();
      await delay();
      check(
        q("dialog[open]") &&
          q("dialog[open]").getBoundingClientRect().bottom <= innerHeight,
        "picker clipped",
      );
      q('button[aria-label="Close model picker"]').click();
      await delay();
      q('[aria-label="Close apps"]').click();
      await delay();
      verify();
      plan = {
        planId: 1,
        missionId: 1,
        title: "App request",
        steps: [
          {
            appId: "alp",
            toolName: "starship.open_app",
            stepId: 1,
            riskTier: 2,
            arguments: {},
            executionStatus: "pending",
            approvalStatus: "pending",
            diffSummary: "Open Audio Labs Pro",
            signatureToken: "sample",
          },
        ],
      };
      emit("plan/approval_needed", { appId: "alp" });
      await delay();
      check(button("Approve")?.disabled, "approval allowed before trust");
      q('[aria-label="Review action"] button').click();
      await delay();
      verify();
      check(
        !!q('[aria-label="Connected apps"]'),
        "missing permission instructions",
      );
      button("Connected Apps").click();
      await delay();
      check(
        q('[aria-label="Connected apps"]').innerText.includes("Tuneup"),
        "missing apps",
      );
      document.title = "PASS " + [innerWidth, innerHeight, y].join(" ");
    } catch (e) {
      document.title = "FAIL " + e.message + " " + e.stack;
    }
  });
})();
