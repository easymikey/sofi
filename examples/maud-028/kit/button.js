customElements.define("x-button", class extends HTMLElement {
  constructor() {
    super();
    this.attachShadow({ mode: "open" }).innerHTML = "<button><slot></slot></button>";
  }
});
