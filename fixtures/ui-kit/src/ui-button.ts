import { html } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import type { PressDetail, Variant } from './types.js';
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
@customElement('ui-button')
export class UiButton extends UiElement {
  /** The text for assistive technology. */
  @property() label = '';
  /** How often the button was pressed. */
  @property({ type: Number }) count = 0;
  /** Whether the button ignores presses. */
  @property({ type: Boolean, reflect: true }) disabled = false;
  /** The look of the button. */
  @property() tone: 'neutral' | 'accent' = 'neutral';
  /** The role of the button. */
  @property() variant: Variant = 'primary';

  private press(event: MouseEvent) {
    this.count += 1;
    this.dispatchEvent(
      new CustomEvent<PressDetail>('ui-press', {
        detail: { count: this.count, shift: event.shiftKey },
      }),
    );
  }

  render() {
    return html`<button part="base" ?disabled=${this.disabled} @click=${this.press}>
      <slot name="icon"></slot><slot></slot>
    </button>`;
  }
}
