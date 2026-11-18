var __decorate = (this && this.__decorate) || function (decorators, target, key, desc) {
    var c = arguments.length, r = c < 3 ? target : desc === null ? desc = Object.getOwnPropertyDescriptor(target, key) : desc, d;
    if (typeof Reflect === "object" && typeof Reflect.decorate === "function") r = Reflect.decorate(decorators, target, key, desc);
    else for (var i = decorators.length - 1; i >= 0; i--) if (d = decorators[i]) r = (c < 3 ? d(r) : c > 3 ? d(target, key, r) : d(target, key)) || r;
    return c > 3 && r && Object.defineProperty(target, key, r), r;
};
import { css, html } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import { UiElement } from './ui-base.js';
/**
 * A button.
 *
 * @fires {CustomEvent<PressDetail>} ui-press - Fired when the button is pressed.
 * @slot - The label.
 * @slot icon - An icon before the label.
 * @csspart base - The native button.
 * @cssproperty --ui-button-color - The text color.
 */
let UiButton = class UiButton extends UiElement {
    constructor() {
        super(...arguments);
        /** The text for assistive technology. */
        this.label = '';
        /** How often the button was pressed. */
        this.count = 0;
        /** Whether the button ignores presses. */
        this.disabled = false;
        /** The look of the button. */
        this.tone = 'neutral';
        /** The role of the button. */
        this.variant = 'primary';
    }
    static { this.styles = css `
    :host { display: inline-block; }
    button {
      display: inline-flex;
      align-items: center;
      gap: 0.4em;
      padding: 0.5em 1em;
      border: 1px solid transparent;
      border-radius: 0.5rem;
      font: inherit;
      cursor: pointer;
      background: #2563eb;
      color: var(--ui-button-color, #fff);
      transition: filter 0.12s, box-shadow 0.12s;
    }
    button:hover:not(:disabled) { filter: brightness(1.1); }
    button:active:not(:disabled) { filter: brightness(0.9); }
    button:focus-visible { outline: none; box-shadow: 0 0 0 3px rgba(37, 99, 235, 0.45); }
    button:disabled { opacity: 0.5; cursor: not-allowed; }
    :host([variant='secondary']) button {
      background: transparent;
      color: var(--ui-button-color, #1f2937);
      border-color: #9ca3af;
    }
    :host([variant='danger']) button { background: #dc2626; }
    :host([variant='danger']) button:focus-visible { box-shadow: 0 0 0 3px rgba(220, 38, 38, 0.45); }
    :host([tone='accent']) button { border-color: #7c3aed; }
    :host([variant='secondary'][tone='accent']) button { color: var(--ui-button-color, #7c3aed); }
    :host([variant='primary'][tone='accent']) button { background: #7c3aed; }
    ::slotted([slot='icon']) { margin-right: 0.25em; }
  `; }
    press(event) {
        this.count += 1;
        this.dispatchEvent(new CustomEvent('ui-press', {
            detail: { count: this.count, shift: event.shiftKey },
        }));
    }
    render() {
        return html `<button part="base" ?disabled=${this.disabled} @click=${this.press}>
      <slot name="icon"></slot><slot></slot>
    </button>`;
    }
};
__decorate([
    property()
], UiButton.prototype, "label", void 0);
__decorate([
    property({ type: Number })
], UiButton.prototype, "count", void 0);
__decorate([
    property({ type: Boolean, reflect: true })
], UiButton.prototype, "disabled", void 0);
__decorate([
    property()
], UiButton.prototype, "tone", void 0);
__decorate([
    property()
], UiButton.prototype, "variant", void 0);
UiButton = __decorate([
    customElement('ui-button')
], UiButton);
export { UiButton };
