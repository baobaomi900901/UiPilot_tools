export interface MacHomeEntry {
  name: string
  id: string
  directory: boolean
  sizeBytes: string | null
  modifiedAt: string | null
  createdAt: string | null
}

export interface MacHomeDirectory {
  path: string
  entries: readonly MacHomeEntry[]
  partial: boolean
}

type Target = Pick<MacHomeEntry, 'name' | 'id'>

export interface MacHomeArtwork {
  name: string
  icon: string | null
  thumbnail: string | null
}

export interface MacHomeBrowserClient {
  list(invocationId: string, directory?: string, expectedId?: string): Promise<MacHomeDirectory>
  artwork(invocationId: string, directory: string, targets: readonly Target[], preview: boolean): Promise<MacHomeArtwork[]>
  open(invocationId: string, directory: string, target: Pick<Target, 'name'> & Partial<Pick<Target, 'id'>>): Promise<void>
}

export function createMacHomeBrowserClient(invoke: <T>(command: string, args: Record<string, unknown>) => Promise<T>): MacHomeBrowserClient {
  return {
    list: (invocationId, directory, expectedId) => invoke('mac_home_list', { invocationId, directory, expectedId }),
    artwork: (invocationId, directory, targets, preview) => invoke('mac_home_artwork', {
      invocationId, directory, targets: targets.map(({ name, id }) => ({ name, id })), preview,
    }),
    open: (invocationId, directory, { name, id }) => invoke('mac_home_open', { invocationId, directory, target: { name, id } }),
  }
}
