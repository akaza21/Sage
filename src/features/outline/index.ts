export const parseSyntaxOutline = async (path: string, content: string) => {
  const { syntaxOutline } = await import("./syntaxOutline");
  return syntaxOutline(path, content);
};
export const loadOutlineSurface = () => import("./OutlineSurface");
