import { LitElement, css, html } from 'lit';

/**
 * A counter with two buttons.
 *
 * @attr {string} name - Form field name for the current count.
 * @fires counter-change - Fired after each click, with the new count in `detail`.
 * @slot - The label before the count.
 * @csspart button - Each of the two buttons.
 * @cssproperty --my-counter-color - The color of the count.
 */
export class MyCounter extends LitElement {
  static properties = {
    count: { type: Number, reflect: true },
    step: { type: Number },
  };

  static styles = css`
    :host { display: inline-flex; align-items: center; gap: 0.5rem; }
    output { min-width: 2ch; text-align: center; color: var(--my-counter-color, inherit); }
    button { font: inherit; padding: 0.2rem 0.7rem; cursor: pointer; }
  `;

  constructor() {
    super();
    this.count = 0;
    this.step = 1;
  }

  get value() {
    return this.count;
  }

  #change(delta) {
    this.count += delta;
    this.dispatchEvent(new CustomEvent('counter-change', { detail: { count: this.count } }));
  }

  render() {
    return html`<slot></slot>
      <button part="button" @click=${() => this.#change(-this.step)}>-</button>
      <output>${this.count}</output>
      <button part="button" @click=${() => this.#change(this.step)}>+</button>`;
  }
}

customElements.define('my-counter', MyCounter);
