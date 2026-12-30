import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { api } from "../api";
import { applyTicketColors, DEFAULT_TICKET_COLORS, resolveTicketColors, type TicketColors } from "../lib/ticket-colors";

const TicketColorContext = createContext<{
  colors: TicketColors;
  unavailable: boolean;
  save: (colors: TicketColors) => Promise<void>;
}>({ colors: DEFAULT_TICKET_COLORS, unavailable: false, save: async () => { throw new Error("编号配色尚未初始化"); } });
export const useTicketColors = () => useContext(TicketColorContext);

export function watchTicketColors(
  request: { current: number },
  update: (state: { colors: TicketColors; unavailable: boolean }) => void,
) {
  let active = true;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const refresh = async (attempt = 0) => {
    clearTimeout(timer);
    const id = ++request.current;
    try {
      const colors = resolveTicketColors(await api.getTicketColors());
      if (active && id === request.current) update({ colors, unavailable: false });
    } catch {
      if (!active || id !== request.current) return;
      const delay = [150, 500, 1500][attempt];
      if (delay === undefined) {
        update({ colors: DEFAULT_TICKET_COLORS, unavailable: true });
        return;
      }
      timer = setTimeout(() => {
        if (active && id === request.current) void refresh(attempt + 1);
      }, delay);
    }
  };
  const reload = () => void refresh();
  reload();
  const dispose = api.onDataChanged(reload);
  window.addEventListener("focus", reload);
  return () => {
    active = false;
    clearTimeout(timer);
    dispose();
    window.removeEventListener("focus", reload);
  };
}

export default function TicketColorProvider({ children }: { children: ReactNode }) {
  const [state, setState] = useState({ colors: DEFAULT_TICKET_COLORS, unavailable: false });
  const request = useRef(0);
  useEffect(() => { applyTicketColors(state.colors); }, [state.colors]);
  useEffect(() => watchTicketColors(request, setState), []);
  const save = async (colors: TicketColors) => {
    await api.setSetting("ticket_colors", JSON.stringify(colors));
    ++request.current;
    setState({ colors, unavailable: false });
  };
  return <TicketColorContext.Provider value={{ ...state, save }}>{children}</TicketColorContext.Provider>;
}
