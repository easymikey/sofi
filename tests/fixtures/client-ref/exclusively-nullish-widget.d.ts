type Empty = null | undefined;
type Partial = string | Missing;
type Inner<T> = T;
type Chain<T> = Inner<T>;
type Cycle = Cycle;
import { Identity, Loop } from './identity.js';
type External = import('./missing.js').State;
