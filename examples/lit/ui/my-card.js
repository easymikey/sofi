import { LitElement, css, html } from 'lit';

/**
 * A card with a heading, a body and an optional footer.
 *
 * @fires card-close - Fired when the close button is clicked.
 * @slot - The body.
 * @slot footer - Content below the body.
 * @csspart base - The card box.
 * @cssproperty --my-card-padding - The inner spacing.
 */
export class MyCard extends LitElement {
  static properties = {
    heading: { type: String },
    closable: { type: Boolean, reflect: true },
  };

  static styles = css`
    :host { display: block; margin: 0.75rem 0; }
    section { border: 1px solid #d1d5db; border-radius: 0.5rem; padding: var(--my-card-padding, 1rem); }
    header { display: flex; justify-content: space-between; font-weight: 600; }
    footer { margin-top: 0.5rem; color: #6b7280; }
    button { font: inherit; border: 0; background: none; cursor: pointer; }
  `;

  constructor() {
    super();
    this.heading = '';
    this.closable = false;
  }

  render() {
    return html`<section part="base">
      <header>
        ${this.heading}
        ${this.closable
          ? html`<button aria-label="Close" @click=${() => this.dispatchEvent(new CustomEvent('card-close'))}>x</button>`
          : ''}
      </header>
      <slot></slot>
      <footer><slot name="footer"></slot></footer>
    </section>`;
  }
}

customElements.define('my-card', MyCard);
