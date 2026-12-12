"""Draw Forkline's own icons (icons/ uses the Lucide file names of `IconName`). Run: python draw.py

Rules (DESIGN.md, "Icons"): 16 px grid, 1.5 px round strokes; the stem is the
object, the branch is the part that bends off and ends in a solid dot (Explore
has a compass needle, Starred a filled star).
Writes icons/ (one colour), nav/ (stem and branch layers) and graph/ (marks).
"""
import math
from pathlib import Path
A=Path(__file__).parent.parent; (A/'nav').mkdir(exist_ok=True); (A/'graph').mkdir(exist_ok=True)
def ring(x,y,r): return f'M{x-r:g} {y}A{r:g} {r:g} 0 1 0 {x+r:g} {y}A{r:g} {r:g} 0 1 0 {x-r:g} {y}Z'
def cross(x,y,r): return f'M{x-r:g} {y-r:g}L{x+r:g} {y+r:g}M{x+r:g} {y-r:g}L{x-r:g} {y+r:g}'
path=lambda d,extra='': f'<path {extra}d="{d}"/>'
dot=lambda x,y,r: f'<circle cx="{x:g}" cy="{y:g}" r="{r:g}" fill="#000" stroke="none"/>'
def write(name,body):
    (A/name).write_text(f'<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="2 2 16 16" fill="none" stroke="#000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">{body}</svg>\n',encoding='utf8',newline='\n')
left=ring(5.25,4.75,2)+'M5.25 6.75V13.25'+ring(5.25,15.25,2)
circle=ring(10,10,6.75); check='M7.1 10.2 9.2 12.2 13 8.1'
star=path('M10 2.75 12.2 7.3 17.2 8 13.6 11.5 14.45 16.5 10 14.1 5.55 16.5 6.4 11.5 2.8 8 7.8 7.3Z','{}')
# name: (IconName file, stem, branch)
nav={
'home':('house',path('M3.25 8.9 10 3.25 16.75 8.9V15A1.75 1.75 0 0 1 15 16.75H5A1.75 1.75 0 0 1 3.25 15Z'),path('M7.75 16.75V14C7.75 12 8.6 11 10.4 11')+dot(11.9,11,1.75)),
'inbox':('inbox',path('M3.25 11.75V14.5A2.25 2.25 0 0 0 5.5 16.75H14.5A2.25 2.25 0 0 0 16.75 14.5V11.75H13.4C12.9 13.1 11.7 13.75 10 13.75S7.1 13.1 6.6 11.75Z'),path('M5.25 3.25V4C5.25 6.25 6.4 7.25 8.5 7.25')+dot(10.4,7.25,1.9)),
'pulls':('git-pull-request',path(left),path('M12.5 2.75 10.4 4.75 12.5 6.75M10.5 4.75H12.5A2.25 2.25 0 0 1 14.75 7V13.25')+dot(14.75,15.25,2.25)),
'issues':('circle-dot',path(circle),dot(10,10,2.1)),
'reviews':('eye',path('M2.75 10C4.7 6.6 7.1 5 10 5S15.3 6.6 17.25 10C15.3 13.4 12.9 15 10 15S4.7 13.4 2.75 10Z'),dot(10,10,2.4)),
'repos':('book-marked',path('M4.25 15V5A1.75 1.75 0 0 1 6 3.25H15.75V16.75H6A1.75 1.75 0 0 1 4.25 15A1.75 1.75 0 0 1 6 13.25H15.75'),path('M8 10.5V9.75C8 8.2 8.8 7.25 10.3 7.25')+dot(11.75,7.25,1.5)),
'explore':('compass',path(circle),path('M13.1 6.9 11.2 11.2 6.9 13.1 8.8 8.8Z','fill="#000" stroke-width="1" ')),
'search':('search',path(ring(8.5,8.5,5.25)),path('M12.4 12.4 14.6 14.6')+dot(15.8,15.8,1.9)),
}
for n,(icon,stem,branch) in nav.items():
    write(f'icons/{icon}.svg',stem+branch); write(f'nav/{n}-stem.svg',stem); write(f'nav/{n}-branch.svg',branch)
write('icons/star.svg',star.replace('{}','')); write('nav/starred-stem.svg',star.replace('{}',''))
write('icons/star-fill.svg',star.replace('{}','fill="#000" ')); write('nav/starred-branch.svg',star.replace('{}','fill="#000" '))
write('icons/git-pull-request-draft.svg',path(left+'M14.75 4.1V5.4M14.75 8.7V10'+ring(14.75,15.25,2)))
write('icons/git-merge.svg',path(left+'M5.25 6.75A4 4 0 0 0 9.25 10.75H12.5')+dot(14.6,10.75,2.25))
write('icons/git-pull-request-closed.svg',path(left+cross(14.75,4.75,2)+'M14.75 9.5V13.25')+dot(14.75,15.25,2.25))
write('icons/circle-check.svg',path(circle+check))
write('icons/bell.svg',path('M10 3.25A4.5 4.5 0 0 1 14.5 7.75V10.4L16.1 13.25H3.9L5.5 10.4V7.75A4.5 4.5 0 0 1 10 3.25Z')+dot(10,16.1,1.5))
sq='M6 3.25H14A2.75 2.75 0 0 1 16.75 6V14A2.75 2.75 0 0 1 14 16.75H6A2.75 2.75 0 0 1 3.25 14V6A2.75 2.75 0 0 1 6 3.25Z'
def solid(shape,cut): return f'<mask id="m"><rect x="2" y="2" width="16" height="16" fill="#fff" stroke="none"/>{cut}</mask><g mask="url(#m)">{path(shape,chr(102)+"ill=\"#000\" ")}</g>'
write('graph/pr-open.svg',path(sq+'M7.75 13V11.25C7.75 9.25 8.75 8.25 10.75 8.25')+dot(12,8.25,1.75))
write('graph/pr-draft.svg',path(sq,'stroke-dasharray="2.6 2.35" '))
write('graph/pr-merged.svg',solid(sq,path('M7 6.5V13.5M7 7C7 9.4 8.2 10.5 10.4 10.5')+dot(12.4,10.5,1.9)))
write('graph/pr-closed.svg',path(sq+cross(10,10,2.4)))
write('graph/issue-open.svg',path(circle)+dot(10,10,2.1))
write('graph/issue-closed.svg',solid(circle,path(check)))

# The rest: actions and objects. No layers; the dot is used where it means something.
def line(name,d,extra=''): write(f'icons/{name}.svg',path(d)+extra)
def turn(name,d,deg): write(f'icons/{name}.svg',f'<g transform="rotate({deg} 10 10)">{path(d)}</g>' if deg else path(d))
for side,deg in (('right',0),('down',90),('left',180),('up',270)):
    turn(f'arrow-{side}','M3.75 10H16.25M11.5 5.25 16.25 10 11.5 14.75',deg)
    turn(f'chevron-{side}','M7.75 5 12.75 10 7.75 15',deg)
line('chevrons-up-down','M6.5 7.5 10 4 13.5 7.5M6.5 12.5 10 16 13.5 12.5')
line('check','M4 10.5 8 14.5 16 5.75')
for n in ('close','x'): line(n,cross(10,10,5))
line('plus','M10 4V16M4 10H16')
for n in ('minus','dash'): line(n,'M4 10H16')
line('menu','M3.5 5.5H16.5M3.5 10H16.5M3.5 14.5H16.5')
for n,at in (('ellipsis',lambda t:(t,10)),('ellipsis-vertical',lambda t:(10,t))):
    write(f'icons/{n}.svg',''.join(dot(*at(t),1.4) for t in (4.75,10,15.25)))
# Signs
line('circle-alert',circle+'M10 6.5V10.5',dot(10,13.4,1))
line('circle-x',circle+cross(10,10,2.4))
line('info',circle+'M10 9.75V13.5',dot(10,6.7,1))
line('triangle-alert','M8.6 4.1A1.6 1.6 0 0 1 11.4 4.1L17 14.1A1.6 1.6 0 0 1 15.6 16.5H4.4A1.6 1.6 0 0 1 3 14.1ZM10 7.75V11',dot(10,13.7,1))
line('clock',circle+'M10 6V10L12.3 11.6',dot(12.5,11.75,1.25))
line('loader-circle','M10 3.75A6.25 6.25 0 1 0 16.25 10',dot(16.25,10,1.5))
# A comet: it also reads as a loader when it does not turn.
write('icons/loader.svg',''.join(dot(10+6*math.sin(k*math.pi/4),10-6*math.cos(k*math.pi/4),.6+.16*k) for k in range(8)))
line('refresh-cw','M16.25 8.25A6.5 6.5 0 0 0 4.6 6.5L3.5 8M3.5 4V8H7.5M3.75 11.75A6.5 6.5 0 0 0 15.4 13.5L16.5 12M16.5 16V12H12.5')
# Theme and sidebar
ray='M10 2.75V4.25'
write('icons/sun.svg',dot(10,10,3.1)+''.join(f'<path transform="rotate({a} 10 10)" d="{ray}"/>' for a in range(0,360,45)))
line('moon','M15.9 11.9A6.4 6.4 0 1 1 8.1 4.1A6.2 6.2 0 0 0 15.9 11.9Z',dot(14.25,5.75,1.75))
line('panel-left-open','M4 3.5V16.5M8 10H16.5M12.5 6 16.5 10 12.5 14')
line('panel-left-close','M4 3.5V16.5M16.5 10H8M12 6 8 10 12 14')
line('panel-left',sq+'M8 3.25V16.75')
line('columns-2',sq+'M10 3.25V16.75')
line('palette','M10 16.75A6.75 6.75 0 1 1 16.75 9.6C16.75 11.4 15.4 12.4 13.7 12.4H12.4A1.6 1.6 0 0 0 11.3 15.1C11.9 15.9 11.3 16.75 10 16.75Z',dot(6.6,10.4,1.15)+dot(8.3,6.9,1.15)+dot(12.4,7.1,1.15))
line('settings','M8.9 3.25A2.2 2.2 0 0 1 11.1 3.25L15.1 5.55A2.2 2.2 0 0 1 16.2 7.45V12.55A2.2 2.2 0 0 1 15.1 14.45L11.1 16.75A2.2 2.2 0 0 1 8.9 16.75L4.9 14.45A2.2 2.2 0 0 1 3.8 12.55V7.45A2.2 2.2 0 0 1 4.9 5.55Z'+ring(10,10,2.4))
line('settings-2','M3.25 6.25H16.75M3.25 13.75H16.75',dot(12.75,6.25,2.25)+dot(7.25,13.75,2.25))
# Objects
line('copy','M8.75 7.25H15.25A1.5 1.5 0 0 1 16.75 8.75V15.25A1.5 1.5 0 0 1 15.25 16.75H8.75A1.5 1.5 0 0 1 7.25 15.25V8.75A1.5 1.5 0 0 1 8.75 7.25ZM4.75 12.75A1.5 1.5 0 0 1 3.25 11.25V4.75A1.5 1.5 0 0 1 4.75 3.25H11.25A1.5 1.5 0 0 1 12.75 4.75')
line('external-link','M8.5 3.75H5A1.75 1.75 0 0 0 3.25 5.5V15A1.75 1.75 0 0 0 5 16.75H14.5A1.75 1.75 0 0 0 16.25 15V11.5M12.25 3.25H16.75V7.75M16.75 3.25 10 10',dot(9.75,10.25,1.5))
line('calendar','M5 4.75H15A1.75 1.75 0 0 1 16.75 6.5V15A1.75 1.75 0 0 1 15 16.75H5A1.75 1.75 0 0 1 3.25 15V6.5A1.75 1.75 0 0 1 5 4.75ZM3.25 8.75H16.75M6.75 2.75V4.75M13.25 2.75V4.75',dot(12.75,12.75,1.6))
page='M11 3H6.25A1.75 1.75 0 0 0 4.5 4.75V15.25A1.75 1.75 0 0 0 6.25 17H13.75A1.75 1.75 0 0 0 15.5 15.25V7.5ZM11 3V7.5H15.5'
line('file',page); line('file-text',page+'M7.5 10.75H12.5M7.5 13.75H10.5')
for n in ('folder','folder-closed'): line(n,'M3 5.75A1.75 1.75 0 0 1 4.75 4H7.6L9.6 6.25H15.25A1.75 1.75 0 0 1 17 8V14.25A1.75 1.75 0 0 1 15.25 16H4.75A1.75 1.75 0 0 1 3 14.25Z')
line('folder-open','M15.5 9V8A1.75 1.75 0 0 0 13.75 6.25H9.6L7.6 4H4.75A1.75 1.75 0 0 0 3 5.75V14.25A1.75 1.75 0 0 0 4.75 16H14.2A1.75 1.75 0 0 0 15.9 14.7L17.25 9H7.4A1.75 1.75 0 0 0 5.75 10.2L4 15.8')
line('book-open','M10 5.5C8.4 4.3 6 3.9 2.9 4V15C6 14.9 8.4 15.3 10 16.5C11.6 15.3 14 14.9 17.1 15V4C14 3.9 11.6 4.3 10 5.5ZM10 5.5V16.5')
line('globe',circle+'M3.25 10H16.75M10 3.25C12 5.2 12.9 7.5 12.9 10S12 14.8 10 16.75C8 14.8 7.1 12.5 7.1 10S8 5.2 10 3.25Z')
line('pin','M6.5 3.25H13.5M8 3.25V8.1L5.25 11.75H14.75L12 8.1V3.25M10 11.75V17')
line('user',ring(10,6.5,3.1)+'M4 16.75C4 14 6.4 12.5 10 12.5S16 14 16 16.75')
line('circle-user',circle+ring(10,8.1,2.2)+'M5.75 15.1C6.5 13.5 8 12.9 10 12.9S13.5 13.5 14.25 15.1')
line('git-commit-horizontal',ring(10,10,3)+'M2.75 10H7M13 10H17.25')
line('git-fork',ring(5.25,4.75,2)+ring(10,15.25,2)+'M5.25 6.75V7.75A2.25 2.25 0 0 0 7.5 10H12.5A2.25 2.25 0 0 0 14.75 7.75V6.75M10 10V13.25',dot(14.75,4.75,2.25))
def off(name,shape):
    slash='d="M3.75 3.75 16.25 16.25"'
    write(f'icons/{name}.svg',f'<mask id="m"><rect x="2" y="2" width="16" height="16" fill="#fff" stroke="none"/><path stroke-width="4.5" {slash}/></mask><g mask="url(#m)">{shape}</g><path {slash}/>')
off('eye-off',''.join(nav['reviews'][1:])); off('star-off',star.replace('{}',''))
