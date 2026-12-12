export type CredentialService = 'youdaoTranslation' | 'baiduTranslation' | 'baiduOcr' | 'deepseek'
export type CredentialStorage = 'keychain' | 'localFile'
export interface CredentialEntry {
  service: CredentialService
  name: string
  enabled: boolean
  needsReview?: true
  configured: boolean
  storage?: CredentialStorage
}
export interface CredentialInventory { revision: string; items: CredentialEntry[] }
export interface CredentialClient {
  unlock?(): Promise<CredentialInventory>
  list(): Promise<CredentialInventory>
  add(input: { service: CredentialService; expectedRevision: string }): Promise<CredentialInventory>
  save(input: { service: CredentialService; name: string; values: Record<string, string>; expectedRevision: string; storage?: CredentialStorage }): Promise<CredentialInventory>
  setEnabled(input: { service: CredentialService; enabled: boolean; expectedRevision: string }): Promise<CredentialInventory>
  remove(input: { service: CredentialService; expectedRevision: string }): Promise<CredentialInventory>
}
