// The rule for the window's style, as far as a tool can hold it: docs/design-language.md, section 1.
// An exception is a `stylelint-disable` comment that says why, after `--`.

const TOKEN = "Use a token (docs/design-language.md).";
const SELECTABLE =
  "Text is selectable unless a rule forbids it, and Blitz selects none that says `user-select: text`: leave the line out.";
const UNDRAWN = "Blitz, which draws mailo's window, does not draw this.";

export default {
  plugins: ["stylelint-declaration-strict-value"],
  reportDescriptionlessDisables: true,
  reportNeedlessDisables: true,
  reportInvalidScopeDisables: true,
  rules: {
    // Mistakes.
    "block-no-empty": true,
    "declaration-block-no-duplicate-properties": true,
    "declaration-block-no-shorthand-property-overrides": true,
    "no-duplicate-selectors": true,
    "property-no-unknown": true,
    "selector-pseudo-class-no-unknown": true,

    // Reach: a rule names what it styles, in as few steps as that takes.
    "declaration-no-important": true,
    "selector-max-id": 0,
    "selector-max-specificity": "0,4,2",
    "selector-disallowed-list": [
      ["/\\*\\|/", "/:root/", "/:focus-visible/", "/:focus-within/", "/:has\\(/"],
      {
        message:
          "Write a plain attribute selector; the focus ring and the tokens are the UI kit's; Blitz has no :has().",
      },
    ],

    // Values are tokens.
    "color-no-hex": [true, { message: TOKEN }],
    "color-named": ["never", { message: TOKEN }],
    "function-disallowed-list": [
      ["rgb", "rgba", "hsl", "hsla", "oklch", "oklab", "color-mix"],
      { message: TOKEN },
    ],
    "scale-unlimited/declaration-strict-value": [
      ["/color$/", "font-size", "z-index", "border-radius"],
      { ignoreValues: ["transparent", "inherit", "currentColor", "0", "none"] },
    ],
    "declaration-property-value-disallowed-list": [
      {
        "/^(margin|padding|gap|row-gap|column-gap)/": ["/(^|[\\s(-])[\\d.]+(px|rem)/"],
        "/^(transition|animation)/": ["/(^|[\\s,])[\\d.]+m?s\\b/", "/cubic-bezier/", "/infinite/"],
        "user-select": ["text", "all", "contain"],
      },
      { message: (property) => (property === "user-select" ? SELECTABLE : TOKEN) },
    ],

    // What the renderer lacks.
    "property-disallowed-list": [
      ["backdrop-filter", "line-clamp", "-webkit-line-clamp", "text-shadow", "mix-blend-mode", "scroll-behavior"],
      { message: UNDRAWN },
    ],
    "at-rule-disallowed-list": [["container", "starting-style"], { message: UNDRAWN }],
  },
  overrides: [
    {
      // The window's own parts, whose looks are a closed set: a new one is a line added here on
      // purpose, not a token reached for because it was near.
      files: ["../../crates/mail-ui/**/*.css", "../../crates/mail-ui-kit/src/style/*.css"],
      rules: {
        "declaration-property-value-allowed-list": [
          {
            // The scale: 26 display, 20 subject, a message's two headings, 16 a pane's title, a
            // message's small heading, 14 message text, 13 a control, 12.5 code, and metadata.
            "font-size": [
              "/^var\\(--fs-(display|subject|heading|heading-3|title|base|reading|control|meta|help)\\)$/",
            ],
            // Content, labels, metadata; danger and warning; the frame's own ink; a link.
            color: ["/^var\\(--(ink|ink-soft|ink-faint|danger|warn|f-ink|accent-text)\\)$/"],
            // A box in the content, a raised panel, a pill, and the marks inside text and controls.
            "border-radius": ["/^var\\(--r-(media|panel|pill|tiny|micro)\\)$/"],
            // A card, a sheet, a popover, and a drop target's inset ring.
            "box-shadow": [
              "/^var\\(--shadow-(1|sheet|pop)\\)$/",
              "/^inset 0 0 0 var\\(--s-2\\) var\\(--[a-z-]+\\)$/",
            ],
            // State is the UI kit's to draw; a part fades wholly in or out.
            opacity: ["0", "1"],
          },
          { message: "Not one of the window's looks (docs/design-language.md)." },
        ],
        "declaration-property-unit-disallowed-list": [
          {
            "/^(top|right|bottom|left|inset)/": ["px", "rem"],
            "/^border(?!-radius)/": ["px", "rem"],
          },
          { message: TOKEN },
        ],
      },
    },
    {
      // The UI kit's parts are styled by the UI kit, and by mailo's own controls built from them.
      files: ["../../crates/mail-ui/**/*.css"],
      rules: {
        "selector-class-pattern": [
          "^(?!ds-)",
          { message: "The UI kit draws its own parts: ask it for a variant, or lay out the box around the part." },
        ],
      },
    },
  ],
};
