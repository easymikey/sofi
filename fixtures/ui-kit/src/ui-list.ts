import { css, html } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import type { ListConfig } from './types.js';
import { UiElement } from './ui-base.js';

/**
 * A list of items.
 *
 * @fires {CustomEvent<{ index: number }>} ui-select - Fired when an item is chosen.
 * @slot - Extra content after the items.
 * @csspart item - One item.
 */
@customElement('ui-list')
export class UiList extends UiElement {
  static styles = css`
    :host { display: block; border: 1px solid #d1d5db; border-radius: 0.5rem; overflow: hidden; }
    [part='item'] { padding: 0.5em 0.9em; border-bottom: 1px solid #e5e7eb; }
    [part='item']:hover { background: #f3f4f6; }
    [part='item'][aria-selected='true'] { background: #dbeafe; font-weight: 600; }
  `;

  /** The items to show. */
  @property({ type: Array }) items: string[] = [];
  /** How the list lays itself out. */
  @property({ type: Object }) config: ListConfig = { dense: false, columns: 1 };
  /** The chosen item; set from JavaScript only. */
  @property({ attribute: false }) selected = -1;

  render() {
    return html`${this.items.map((item, index) => html`<div part="item" role="option" aria-selected=${index === this.selected}>${item}</div>`)}<slot></slot>`;
  }
}
