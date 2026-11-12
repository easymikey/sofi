var __decorate = (this && this.__decorate) || function (decorators, target, key, desc) {
    var c = arguments.length, r = c < 3 ? target : desc === null ? desc = Object.getOwnPropertyDescriptor(target, key) : desc, d;
    if (typeof Reflect === "object" && typeof Reflect.decorate === "function") r = Reflect.decorate(decorators, target, key, desc);
    else for (var i = decorators.length - 1; i >= 0; i--) if (d = decorators[i]) r = (c < 3 ? d(r) : c > 3 ? d(target, key, r) : d(target, key)) || r;
    return c > 3 && r && Object.defineProperty(target, key, r), r;
};
import { html } from 'lit';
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
