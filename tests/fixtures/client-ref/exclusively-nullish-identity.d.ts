type Identity<T> = T;
type Partial = null;
type Loop = import('./identity.js').Loop;
