import { css, html } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import type { Size } from '@sofi-fixtures/ui-kit/types.js';
import { UiElement } from './ui-base.js';

/**
 * A badge.
 *
 * @slot - The text of the badge.
 * @csspart label - The text wrapper.
 * @cssproperty --ui-badge-background - The background color.
 */
@customElement('ui-badge')
export class UiBadge extends UiElement {
  static styles = css`
    :host { display: inline-block; vertical-align: middle; }
    [part='label'] {
      display: inline-block;
      padding: 0.15em 0.7em;
      border-radius: 999px;
      background: var(--ui-badge-background, #e5e7eb);
      color: #111827;
      font-size: 0.875rem;
      line-height: 1.4;
    }
    :host([size='small']) [part='label'] { font-size: 0.75rem; padding: 0.1em 0.5em; }
    :host([size='large']) [part='label'] { font-size: 1.125rem; padding: 0.25em 0.9em; }
    :host([busy]) [part='label'] { animation: pulse 1.4s ease-in-out infinite; }
    @keyframes pulse { 50% { opacity: 0.55; } }
  `;

  /** The size of the badge. */
  @property({ reflect: true }) size: Size = 'medium';

  render() {
    return html`<span part="label"><slot></slot></span>`;
  }
}
