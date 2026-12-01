/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** This app's canister, where the page's own host does not name it. */
  readonly VITE_CANISTER_ID?: string;
  /** "1" or "0". Unset, the page decides from its host. */
  readonly VITE_FETCH_ROOT_KEY?: string;
}
