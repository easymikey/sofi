class FileBadge extends HTMLElement {
  constructor() {
    super();
    const root = this.attachShadow({ mode: 'open' });
    const style = document.createElement('style');
    style.textContent = `
      :host { display: inline-block; padding: .3rem .6rem; border-radius: .4rem;
              font: 700 .8rem monospace; text-transform: uppercase;
              color: #334155; background: #e2e8f0; }
      :host([format=pdf]) { color: #9f1239; background: #ffe4e6; }
      :host([format=csv]) { color: #065f46; background: #d1fae5; }
    `;
    root.append(style, document.createElement('slot'));
  }
}
customElements.define('file-badge', FileBadge);
