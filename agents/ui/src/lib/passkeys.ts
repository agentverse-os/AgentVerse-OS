// Passkeys for "Settings → Sign-in and devices": the JSON forms the core speaks (cloudd webauthn.rs — base64url fields)
// to and from what `navigator.credentials` takes and gives, the same conversions as the login page (cloudd/login/app.js).

/** The browser can make and use passkeys at all (a secure context with the WebAuthn API). */
export const passkeysHere = (): boolean => typeof window !== 'undefined' && window.isSecureContext && typeof window.PublicKeyCredential === 'function' && typeof navigator.credentials?.create === 'function';

const b64 = (buf: ArrayBuffer): string => { const a = new Uint8Array(buf); let s = ''; for (let i = 0; i < a.length; i++) s += String.fromCharCode(a[i]); return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, ''); };
const unb64 = (s: string): Uint8Array<ArrayBuffer> => Uint8Array.from(atob(String(s).replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((String(s).length + 3) % 4)), (c) => c.charCodeAt(0));
type JsonCred = { id: string; type?: string; transports?: string[] };

/** `PublicKeyCredentialCreationOptions` from the core's JSON. */
export function creationOptions(o: Record<string, unknown>): PublicKeyCredentialCreationOptions {
  const user = o.user as { id: string; name: string; displayName: string };
  const exclude = (Array.isArray(o.excludeCredentials) ? o.excludeCredentials : []) as JsonCred[];
  return { ...(o as unknown as PublicKeyCredentialCreationOptions), challenge: unb64(String(o.challenge)), user: { ...user, id: unb64(user.id) }, excludeCredentials: exclude.map((c) => ({ type: 'public-key' as const, id: unb64(c.id), ...(c.transports ? { transports: c.transports as AuthenticatorTransport[] } : {}) })) };
}

/** What the core takes for a registration (`PublicKeyCredential.toJSON()`'s shape). */
export function registrationJson(c: PublicKeyCredential) {
  const r = c.response as AuthenticatorAttestationResponse;
  return { id: c.id, rawId: b64(c.rawId), type: c.type, response: { clientDataJSON: b64(r.clientDataJSON), attestationObject: b64(r.attestationObject), transports: typeof r.getTransports === 'function' ? r.getTransports() : [] } };
}

/** The kind of this device from its user agent (a guess): the default name of a new device, the icon of a row. */
export function kindOf(ua: string, touchPoints = 0): 'phone' | 'tablet' | 'computer' {
  if (/iPad|Tablet|PlayBook|Silk/i.test(ua) || (/Macintosh/.test(ua) && touchPoints > 1) || (/Android/i.test(ua) && !/Mobile/i.test(ua))) return 'tablet';
  if (/Mobi|iPhone|iPod|Android/i.test(ua)) return 'phone';
  return 'computer';
}
export const thisDevice = () => kindOf(typeof navigator === 'undefined' ? '' : navigator.userAgent, typeof navigator === 'undefined' ? 0 : navigator.maxTouchPoints || 0);
