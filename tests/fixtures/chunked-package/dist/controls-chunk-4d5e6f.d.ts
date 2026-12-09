type CheckboxShape = 'square' | 'circle';
type InputColor = 'brand' | 'dark' | 'dark-fixed' | 'light';
declare class AcmeCheckbox { shape: CheckboxShape; }
declare class AcmeSelect { color: InputColor; }
export { AcmeSelect as p, AcmeCheckbox as t };
