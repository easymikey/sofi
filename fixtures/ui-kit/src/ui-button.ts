import { css, html } from 'lit';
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
  static styles = css`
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
  `;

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
