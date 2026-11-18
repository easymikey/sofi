export type { Size } from './a.js';
/** Not the DOM `Event`: declared by the package, so not a host type. */
export interface Event {
    handle(): void;
}
