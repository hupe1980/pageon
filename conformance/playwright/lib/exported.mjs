// Stands in for `@playwright/test`'s `test` so a file from `pageon workflow export` runs against
// a pageon page: the real `expect`, and `test()` collected instead of run by the runner.
import { expect } from '@playwright/test';

export { expect };
export const tests = [];
export const test = (name, fn) => tests.push({ name, fn });
