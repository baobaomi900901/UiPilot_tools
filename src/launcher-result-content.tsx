import { Star } from 'lucide-react'
import { BuiltInResultIcon } from './builtin-result-icon'
import { PluginIcon } from './plugin-icon'
import type { ViewResult } from './protocol'

type ResultContent = Pick<ViewResult, 'title' | 'subtitle' | 'iconKind' | 'pluginIconUrl' | 'icon' | 'detail' | 'favorite'>

// The caller owns focus, activation and any trailing controls.
export function LauncherResultContent({ item, showDetail = true, plugin = false }: {
  item: ResultContent
  showDetail?: boolean
  plugin?: boolean
}) {
  return <>
    <span className="result-icon" aria-hidden="true">
      {item.iconKind ? (
        <BuiltInResultIcon kind={item.iconKind} />
      ) : item.pluginIconUrl || plugin ? (
        <PluginIcon iconUrl={item.pluginIconUrl} size={28} />
      ) : (
        <>
          <span className="app-mark" hidden={item.icon !== undefined} />
          {item.icon ? (
            <img
              className="result-icon-image"
              src={item.icon}
              alt=""
              aria-hidden="true"
              draggable={false}
              onError={(event) => {
                event.currentTarget.hidden = true
                const fallback = event.currentTarget.previousElementSibling
                if (fallback instanceof HTMLElement) fallback.hidden = false
              }}
            />
          ) : null}
        </>
      )}
    </span>
    <span className="result-copy">
      <span className="result-title-line">
        <span className="result-title">{item.title}</span>
        {item.favorite?.favorite ? (
          <Star
            aria-label="常用"
            className="result-favorite-star"
            fill="currentColor"
            size={14}
            strokeWidth={1.8}
          />
        ) : null}
      </span>
      {item.subtitle ? <span className="result-subtitle" title={item.subtitle}>{item.subtitle}</span> : null}
      {item.detail && showDetail ? <span className="result-detail">{item.detail}</span> : null}
    </span>
  </>
}
