// A page with a strict content security policy, for both harnesses.
import { html, site } from './pageon.mjs';

const strict = () => html('https://strict.test/', `<title>Strict</title><button id=b>Go</button>
    <script nonce=n>window.own = () => { try { return eval('1 + 1') } catch (e) { return e.name } }</script>
    <script>window.injected = true</script>`, {
  headers: [['content-type', 'text/html'], ['content-security-policy', "script-src 'nonce-n'"]],
});

export const policySite = () => site([strict(), strict()]);

